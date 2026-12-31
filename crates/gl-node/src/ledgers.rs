//! The ledgers a node serves, and each request's way to its own
//! (`docs/build-log/003-multi-ledger-node`).
//!
//! Every ledger is served by a router of its own — `/graphql` behind that
//! ledger's auth (the operator key, or a person's key from *its* access list)
//! and `/health` — built from its [`RunningLedger`]. The node's routes name the
//! ledger: `/graphql` and `/health` are the `default` ledger's, as before 003;
//! `/ledgers/<name>/graphql` and `/ledgers/<name>/health` are the others'. The
//! request is handed to that ledger's router with the ledger's name stripped,
//! so each ledger sees exactly the requests it saw as a node of its own.
//!
//! A name this node does not serve — unknown, refused at boot, or not a ledger
//! name at all — answers exactly as a wrong key does (401), unless the caller
//! holds the operator key (404 unknown, 503 failed): a stranger learns nothing
//! about which companies a node serves. A named ledger's `/health` needs a key
//! that ledger accepts, for the same reason.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{middleware, Json, Router};
use serde_json::json;
use tokio::sync::{Mutex, RwLock};
use tower::ServiceExt;
use tracing::{warn, Instrument};

use crate::auth::{self, AuthenticationState};
use crate::config::{is_valid_ledger_name, LedgerConfiguration, DEFAULT_LEDGER};
use crate::graphql::{graphiql_handler, graphql_handler, ApplicationSchema};
use crate::health::{health_handler, HealthState};
use crate::ledger_runtime::RunningLedger;
use crate::rate_limit::{
    caller_identity, peer_of, too_many_requests, RateLimiter, LEDGER_MAXIMUM_BUCKETS,
    OPERATOR_IDENTITY,
};
use crate::request_log::RequestNote;
use crate::sign_in::Keyless;

/// A ledger's request slots (003, step 3): GraphQL requests it serves at once.
type Slots = Arc<tokio::sync::Semaphore>;

/// One ledger as the node holds it.
enum Served {
    Running {
        router: Router,
        authentication: AuthenticationState,
        /// The same slots the router's `/graphql` takes from; all of them
        /// taken back is every request it was serving finished (step 4).
        slots: Slots,
        /// The settings it was started with and its node id (`None` for a
        /// ledger built from parts): the node endpoint's checks and list.
        configuration: Option<Box<LedgerConfiguration>>,
        node_identifier: Option<String>,
        /// Its ledger, for the label the node endpoint lists (011 unit 2).
        ledger: crate::graphql::SharedLedger,
        /// This ledger's own GraphQL rate limit: a client's budget is per
        /// ledger (003 step 3, the maintainer's choice).
        limiter: RateLimiter,
        /// Taken by [`Ledgers::stop_all`]; `None` for a ledger built from
        /// parts (tests).
        running: Mutex<Option<Box<RunningLedger>>>,
    },
    /// Refused at boot; the reason is the boot log's.
    Failed(String),
}

/// A ledger taken out of the registry ([`Ledgers::take`]).
pub(crate) enum Taken {
    /// It was served; here to stop (`None`: built from parts, or stopping).
    Running(Option<Box<RunningLedger>>),
    /// It was refused at boot: nothing runs.
    Failed,
}

/// One ledger as the node endpoint lists it.
pub(crate) struct LedgerState {
    pub name: String,
    /// Why it is not served; `None` when it is.
    pub reason: Option<String>,
    pub node_identifier: Option<String>,
    /// Its P2P endpoint's UDP port, when fixed.
    pub listen_port: Option<u16>,
    /// Its display label (011 unit 2); none until one is set, or when it is
    /// not served.
    pub label: Option<String>,
}

/// `config`'s fixed P2P port: none with P2P off, or a random port (`0`).
pub(crate) fn fixed_listen_port(configuration: &LedgerConfiguration) -> Option<u16> {
    (configuration.peer_to_peer.enabled && configuration.peer_to_peer.listen_port != 0)
        .then_some(configuration.peer_to_peer.listen_port)
}

/// The node's ledgers, by name.
#[derive(Clone)]
pub(crate) struct Ledgers {
    by_name: Arc<RwLock<BTreeMap<String, Arc<Served>>>>,
    /// The operator key's check: the node's own key, admin of every ledger.
    operator: AuthenticationState,
    /// `http.maxRequestsPerLedger`.
    maximum_requests: usize,
    /// The GraphQL limiter every ledger's own is a twin of.
    template: RateLimiter,
    /// The budget every caller no ledger accepts shares, per client — no key,
    /// a wrong key, a name not served: making names up buys no budget, and a
    /// stranger's 429 comes at the same count whatever name it tries.
    strangers: RateLimiter,
}

/// A ledger's own router: `/graphql` behind its auth and its request slots
/// (auth first, so only a caller the ledger accepts takes a slot — a stranger
/// can neither fill a ledger's slots nor tell a busy ledger from no ledger),
/// and `/health`.
pub(crate) fn ledger_router(
    name: &str,
    schema: ApplicationSchema,
    authentication: AuthenticationState,
    health: HealthState,
    graphiql: bool,
    slots: Slots,
) -> Router {
    let graphql = if graphiql {
        Router::new().route("/graphql", get(graphiql_handler).post(graphql_handler))
    } else {
        Router::new().route("/graphql", post(graphql_handler))
    };
    // 011 unit 8a: the books as a clean Beancount file, behind the same key
    // check and slots as `/graphql`.
    let download = Router::new()
        .route("/ledger.bean", get(ledger_file))
        .with_state(LedgerDownload {
            ledger: health.ledger.clone(),
            name: name.to_owned(),
        });
    // 013: signing in, setting a password and signing out need no key, so
    // they sit outside the key check, as `/health` does.
    let keyless = crate::sign_in::routes(authentication.access.clone());
    graphql
        .with_state(schema)
        .merge(download)
        .layer(middleware::from_fn_with_state(slots, take_a_slot))
        .layer(middleware::from_fn_with_state(
            authentication,
            auth::authentication_middleware,
        ))
        .merge(
            Router::new()
                .route("/health", get(health_handler))
                .with_state(health),
        )
        .merge(keyless)
}

/// What `/ledger.bean` reads: the company's books, and its name for the file.
#[derive(Clone)]
struct LedgerDownload {
    ledger: crate::graphql::SharedLedger,
    name: String,
}

/// `GET /ledger.bean` (011 unit 8a): the books as a clean Beancount file
/// ([`ledger::serialize::clean_file_serialize`]), to any key the company
/// accepts: one `open` per account with its metadata, no envelope, no access
/// record, and titled with the company's label, or its name without one.
/// The served records and the metadata are copied under the read lock,
/// which is then let go; the file is written on a blocking thread, so
/// a large ledger's writing holds up neither writers nor the async workers.
async fn ledger_file(State(file): State<LedgerDownload>) -> Response {
    let (directives, metadata, title) = {
        let service = file.ledger.read().await;
        let directives: Vec<ledger::model::Directive> =
            service.current_directives().into_iter().cloned().collect();
        let metadata = crate::account_metadata::current(service.dag().account_metadata_records());
        let label = crate::company_label::current(service.dag().label_records());
        (
            directives,
            metadata,
            label.unwrap_or_else(|| file.name.clone()),
        )
    };
    let written = tokio::task::spawn_blocking(move || {
        let references: Vec<&ledger::model::Directive> = directives.iter().collect();
        ledger::serialize::clean_file_serialize(&references, &metadata, &title)
    })
    .await;
    let Ok(text) = written else {
        warn!("the clean ledger file could not be written");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let disposition = format!("attachment; filename=\"{}.bean\"", file.name);
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_owned(),
            ),
            (axum::http::header::CONTENT_DISPOSITION, disposition),
        ],
        text,
    )
        .into_response()
}

/// Serve the request in one of the ledger's slots, or answer 503
/// `LEDGER_BUSY` when all are in use (003, step 3): a ledger flooded by its
/// own callers slows only itself.
///
/// 009: the 503 is a key holder's (auth runs first), so it carries a
/// [`RequestNote`]: its request line names them, "the app is slow".
async fn take_a_slot(
    State(slots): State<Slots>,
    request: Request,
    next: middleware::Next,
) -> Response {
    let Ok(_slot) = slots.try_acquire_owned() else {
        let caller = request.extensions().get::<crate::access_control::Caller>();
        let mut response = refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "LEDGER_BUSY",
            "this ledger is serving as many requests as it takes at once; try again shortly"
                .to_owned(),
        );
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("1"),
        );
        // Only with a caller: without one (never, behind auth) the 503's line
        // says `user=-`, as for any answer nobody behind a key made.
        return match caller {
            Some(caller) => RequestNote::new(Some(caller), None, 0).attach(response),
            None => response,
        };
    };
    next.run(request).await
}

impl Ledgers {
    /// No ledgers yet; `operator_enabled` and `operator_key` are `auth.enabled`
    /// and the node's key; `maximum_requests` is `http.maxRequestsPerLedger`.
    pub(crate) fn new(
        operator_enabled: bool,
        operator_key: String,
        maximum_requests: usize,
        limiter: RateLimiter,
    ) -> Self {
        Ledgers {
            strangers: limiter.twin(),
            template: limiter,
            by_name: Arc::default(),
            operator: AuthenticationState {
                enabled: operator_enabled,
                api_key: operator_key,
                access: None,
            },
            maximum_requests,
        }
    }

    /// A ledger's own GraphQL limiter: the config file's ledger keeps the full
    /// table it always had; a folder ledger's holds fewer clients
    /// ([`LEDGER_MAXIMUM_BUCKETS`]), so a node of many is bounded as one was.
    fn limiter_for(&self, name: &str) -> RateLimiter {
        let limiter = self.template.twin();
        if name == DEFAULT_LEDGER {
            limiter
        } else {
            limiter.with_maximum_buckets(LEDGER_MAXIMUM_BUCKETS)
        }
    }

    fn slots(&self) -> Slots {
        Arc::new(tokio::sync::Semaphore::new(self.maximum_requests))
    }

    /// Serve `running` as `name`. GraphiQL is the `default` ledger's only (its
    /// page posts to `/graphql`). A name already held is never replaced
    /// (review I-1): `running` comes back, for the caller to stop.
    pub(crate) async fn insert_running(
        &self,
        name: &str,
        running: RunningLedger,
        graphiql: bool,
    ) -> Result<(), Box<RunningLedger>> {
        let mut by_name = self.by_name.write().await;
        if by_name.contains_key(name) {
            return Err(Box::new(running));
        }
        let slots = self.slots();
        let router = ledger_router(
            name,
            running.schema.clone(),
            running.authentication.clone(),
            running.health.clone(),
            graphiql && name == DEFAULT_LEDGER,
            slots.clone(),
        );
        let served = Served::Running {
            router,
            authentication: running.authentication.clone(),
            slots,
            configuration: Some(Box::new(running.configuration.clone())),
            node_identifier: running.node_identifier.clone(),
            ledger: running.health.ledger.clone(),
            limiter: self.limiter_for(name),
            running: Mutex::new(Some(Box::new(running))),
        };
        by_name.insert(name.to_owned(), Arc::new(served));
        Ok(())
    }

    /// Serve a ledger built from its parts, with nothing to stop (tests; a
    /// fresh registry, so the lock is free).
    #[cfg(test)]
    pub(crate) fn insert_parts(
        &self,
        name: &str,
        schema: ApplicationSchema,
        authentication: AuthenticationState,
        health: HealthState,
        graphiql: bool,
    ) {
        let slots = self.slots();
        let health_ledger = health.ledger.clone();
        let served = Served::Running {
            router: ledger_router(
                name,
                schema,
                authentication.clone(),
                health,
                graphiql,
                slots.clone(),
            ),
            authentication,
            slots,
            configuration: None,
            node_identifier: None,
            ledger: health_ledger,
            limiter: self.limiter_for(name),
            running: Mutex::new(None),
        };
        self.by_name
            .try_write()
            .expect("a fresh registry")
            .insert(name.to_owned(), Arc::new(served));
    }

    /// Record `name` as refused at boot, for `reason` — unless a ledger of
    /// that name is already held, which a refusal never replaces (review I-1:
    /// it would orphan a running ledger, its lock released and its tasks
    /// still writing).
    pub(crate) async fn insert_failed(&self, name: &str, reason: String) {
        self.by_name
            .write()
            .await
            .entry(name.to_owned())
            .or_insert_with(|| Arc::new(Served::Failed(reason)));
    }

    /// How many ledgers are served (not counting the refused).
    pub(crate) async fn running_count(&self) -> usize {
        self.by_name
            .read()
            .await
            .values()
            .filter(|served| matches!(***served, Served::Running { .. }))
            .count()
    }

    /// Stop every running ledger — the shutdown half of each, all at once
    /// (003, step 3): a node with many ledgers compacts them in parallel, so
    /// it fits in the time a container stop allows.
    pub(crate) async fn stop_all(&self) {
        let all: Vec<(String, Arc<Served>)> = self
            .by_name
            .read()
            .await
            .iter()
            .map(|(name, served)| (name.clone(), served.clone()))
            .collect();
        let mut stopping = tokio::task::JoinSet::new();
        for (name, served) in all {
            if let Served::Running { running, .. } = &*served {
                if let Some(running) = running.lock().await.take() {
                    stopping.spawn(
                        running
                            .stop()
                            .instrument(tracing::info_span!("ledger", ledger = %name)),
                    );
                }
            }
        }
        while let Some(stopped) = stopping.join_next().await {
            if let Err(error) = stopped {
                warn!(%error, "a ledger's shutdown did not finish");
            }
        }
    }

    /// Stop serving `name` (003 step 4): no new request reaches it, and once
    /// every request it was serving has finished — all its slots taken back,
    /// so none is left to write after its stop, perhaps into a ledger added
    /// later under the same name — it comes back for the caller to stop. A
    /// request routed to it just before then answers 503 `LEDGER_BUSY`. The
    /// wait is bounded by `http.requestTimeoutSeconds`, which ends any request.
    /// `None` when `name` is not held.
    pub(crate) async fn take(&self, name: &str) -> Option<Taken> {
        let served = self.by_name.write().await.remove(name)?;
        match &*served {
            Served::Running { slots, running, .. } => {
                let all = u32::try_from(self.maximum_requests).unwrap_or(u32::MAX);
                // Never closed but here, after this ledger left the map.
                if let Ok(drained) = slots.acquire_many(all).await {
                    drained.forget();
                }
                slots.close();
                Some(Taken::Running(running.lock().await.take()))
            }
            Served::Failed(_) => Some(Taken::Failed),
        }
    }

    /// One of served ledger `name`'s request slots, as a request in flight
    /// holds it (tests).
    #[cfg(test)]
    pub(crate) async fn slot_for_test(&self, name: &str) -> tokio::sync::OwnedSemaphorePermit {
        match &*self.get(name).await.expect("served") {
            Served::Running { slots, .. } => {
                Arc::clone(slots).try_acquire_owned().expect("a free slot")
            }
            Served::Failed(_) => panic!("{name} is served"),
        }
    }

    /// Served ledger `name`'s bank connections, when it holds them (007): what
    /// a removal closes before it judges the store.
    pub(crate) async fn plaid_of(&self, name: &str) -> Option<Arc<crate::plaid::PlaidService>> {
        match &*self.get(name).await? {
            Served::Running { running, .. } => running.lock().await.as_ref()?.plaid.clone(),
            Served::Failed(_) => None,
        }
    }

    /// Served ledger `name`'s peers (011 unit 15), for `setPeerDetails`; none
    /// with P2P off, or when it is not served.
    pub(crate) async fn mesh_peers_of(&self, name: &str) -> Option<crate::mesh_peers::MeshPeers> {
        match &*self.get(name).await? {
            Served::Running { running, .. } => running.lock().await.as_ref()?.mesh_peers.clone(),
            Served::Failed(_) => None,
        }
    }

    /// Answer a Plaid webhook for ledger `name` (007 step 6d): its Plaid
    /// service and schema, when it is served with `plaid.enabled`; 401, as
    /// for a call that is not Plaid's, otherwise. No API key:
    /// [`crate::plaid_webhook`] verifies Plaid's signature instead.
    pub(crate) async fn plaid_webhook(&self, name: &str, request: Request) -> Response {
        let client = self.strangers.client_of(&request);
        // The body first, for every name alike: a cap met only for a served
        // ledger would tell one from a name not served.
        let (parts, body) = request.into_parts();
        let Ok(body) =
            axum::body::to_bytes(body, crate::plaid_webhook::MAXIMUM_WEBHOOK_BYTES).await
        else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let found = match self.get(name).await.as_deref() {
            Some(Served::Running { running, .. }) => {
                running.lock().await.as_ref().and_then(|running| {
                    Some((
                        running.plaid.clone()?,
                        running.schema.clone(),
                        running.tasks(),
                    ))
                })
            }
            _ => None,
        };
        // A name not served, or served without Plaid, is answered as a call
        // that is not Plaid's: 401 for every name, so the route tells no
        // stranger which companies this node serves (as `dispatch` does).
        let Some((plaid, schema, tasks)) = found else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        crate::plaid_webhook::handle(plaid, schema, tasks, client, &parts.headers, body)
            .instrument(tracing::info_span!("ledger", ledger = %name))
            .await
    }

    /// Fetch every bank of served ledger `name` now, in the background (015
    /// unit 4, `FETCH_AGAIN`); nothing when it isn't served with Plaid on.
    pub(crate) async fn synchronize_banks(&self, name: &str) {
        let found = match self.get(name).await.as_deref() {
            Some(Served::Running { running, .. }) => {
                running.lock().await.as_ref().and_then(|running| {
                    Some((
                        running.plaid.clone()?,
                        running.schema.clone(),
                        running.tasks(),
                    ))
                })
            }
            _ => None,
        };
        if let Some((plaid, schema, tasks)) = found {
            crate::plaid_webhook::synchronize_every_bank(plaid, schema, tasks)
                .instrument(tracing::info_span!("ledger", ledger = %name))
                .await;
        }
    }

    /// Whether `name` is held, served or refused.
    pub(crate) async fn holds(&self, name: &str) -> bool {
        self.by_name.read().await.contains_key(name)
    }

    /// Every ledger held, by name: served or refused, and why; no labels
    /// (`label` none), so no ledger's lock is waited on.
    pub(crate) async fn states(&self) -> Vec<LedgerState> {
        self.states_reading_labels(false).await
    }

    /// [`Self::states`] with each served ledger's label (011 unit 2): what
    /// the node endpoint's `ledgers` lists. The labels are read after the
    /// registry's lock is let go, so a ledger busy writing holds up this
    /// list, not the registry.
    pub(crate) async fn labelled_states(&self) -> Vec<LedgerState> {
        self.states_reading_labels(true).await
    }

    async fn states_reading_labels(&self, read_labels: bool) -> Vec<LedgerState> {
        let held: Vec<(String, Arc<Served>)> = self
            .by_name
            .read()
            .await
            .iter()
            .map(|(name, served)| (name.clone(), Arc::clone(served)))
            .collect();
        let mut states = Vec::with_capacity(held.len());
        for (name, served) in held {
            states.push(match &*served {
                Served::Running {
                    node_identifier,
                    configuration,
                    ledger,
                    ..
                } => LedgerState {
                    name,
                    reason: None,
                    node_identifier: node_identifier.clone(),
                    listen_port: configuration.as_deref().and_then(fixed_listen_port),
                    label: if read_labels {
                        crate::company_label::current(ledger.read().await.dag().label_records())
                    } else {
                        None
                    },
                },
                Served::Failed(reason) => LedgerState {
                    name,
                    reason: Some(reason.clone()),
                    node_identifier: None,
                    listen_port: None,
                    label: None,
                },
            });
        }
        states
    }

    /// Served ledger `name`'s books, settings and node id (015): what a
    /// start-over reads what the company keeps from.
    pub(crate) async fn books_of(
        &self,
        name: &str,
    ) -> Option<(
        crate::graphql::SharedLedger,
        LedgerConfiguration,
        Option<String>,
    )> {
        match &*self.get(name).await? {
            Served::Running { running, .. } => {
                let guard = running.lock().await;
                let running = guard.as_ref()?;
                Some((
                    running.health.ledger.clone(),
                    running.configuration.clone(),
                    running.node_identifier.clone(),
                ))
            }
            Served::Failed(_) => None,
        }
    }

    /// Served ledger `name`'s schema, for a change the node endpoint makes
    /// through it as the operator (`addLedger`'s label, 011 unit 2); none for
    /// a ledger not served, or built from parts.
    pub(crate) async fn schema_of(&self, name: &str) -> Option<ApplicationSchema> {
        match &*self.get(name).await? {
            Served::Running { running, .. } => Some(running.lock().await.as_ref()?.schema.clone()),
            Served::Failed(_) => None,
        }
    }

    /// The settings of every served ledger but `except`, the config file's
    /// first: what a ledger added or restarted must not conflict with.
    pub(crate) async fn served_configurations(
        &self,
        except: &str,
    ) -> Vec<(String, LedgerConfiguration)> {
        let by_name = self.by_name.read().await;
        let mut configurations: Vec<(String, LedgerConfiguration)> = by_name
            .iter()
            .filter(|(name, _)| name.as_str() != except)
            .filter_map(|(name, served)| match &**served {
                Served::Running {
                    configuration: Some(configuration),
                    ..
                } => Some((name.clone(), (**configuration).clone())),
                _ => None,
            })
            .collect();
        configurations.sort_by_key(|(name, _)| name != DEFAULT_LEDGER);
        configurations
    }

    /// Whether `headers` carry the operator key (or auth is off).
    pub(crate) async fn is_operator(&self, headers: &axum::http::HeaderMap) -> bool {
        !self.operator.enabled || self.operator.authenticate(headers).await.is_some()
    }

    /// Whether `headers` carry the operator key itself (011 unit 2c): unlike
    /// [`Self::is_operator`], false on a node with auth off, where every
    /// caller is the operator and none has a key to be counted by.
    pub(crate) async fn is_operator_key(&self, headers: &axum::http::HeaderMap) -> bool {
        self.operator.enabled && self.operator.authenticate(headers).await.is_some()
    }

    async fn get(&self, name: &str) -> Option<Arc<Served>> {
        self.by_name.read().await.get(name).cloned()
    }

    /// Hand `request` to ledger `name`'s router as `path`, or answer for a
    /// ledger that is not served. `health`: a named ledger's `/health` needs a
    /// key the ledger accepts.
    async fn dispatch(&self, name: &str, path: &str, request: Request, health: bool) -> Response {
        let served = if is_valid_ledger_name(name) {
            self.get(name).await
        } else {
            None
        };
        let operator = self.is_operator(request.headers()).await;
        // GraphQL's rate limit, per caller and ledger — for callers the ledger
        // accepts (its people, the operator), whose requests are charged to
        // the ledger's own table. Everyone else — no key, a wrong key, a name
        // not served — shares one strangers' table per client, so a stranger
        // sees the same budget whatever name it tries: choosing the table by
        // the name alone told a spent budget (429) from a fresh one (401) and
        // so which names are served (review). Every request is charged once,
        // before anything but the key checks runs.
        //
        // 011 unit 2c: in the ledger's table a caller with a key is charged
        // by who it is (`http.rateLimit.perKey`), so people behind one
        // address no longer share a budget; on a node with auth off there is
        // no key to tell callers apart by, and they stay charged per address
        // (`perAddress`), as strangers are.
        if !health {
            let accepted = match served.as_deref() {
                Some(Served::Running {
                    authentication,
                    limiter,
                    ..
                }) => {
                    if operator {
                        let identity = self.operator.enabled.then(|| OPERATOR_IDENTITY.to_owned());
                        Some((limiter, identity))
                    } else {
                        authentication
                            .authenticate(request.headers())
                            .await
                            .map(|caller| (limiter, Some(caller_identity(&caller))))
                    }
                }
                _ => None,
            };
            let (limiter, identity) = accepted.unwrap_or((&self.strangers, None));
            // L-158 (T104, 009 unit 0): `name` is the caller's, percent-decoded
            // and not yet checked, and the limiter's warnings (L-37, M-21) are
            // written inside this span: a `%0A` in the name would start a
            // forged line (M-41). Only a name the node could serve is shown.
            let logged_name = if is_valid_ledger_name(name) {
                name
            } else {
                "-"
            };
            let allowed = tracing::info_span!("ledger", ledger = %logged_name).in_scope(|| {
                match identity.as_deref() {
                    Some(identity) => limiter.allow_caller(identity),
                    None => limiter.allow_request(peer_of(&request), request.headers()),
                }
            });
            if !allowed {
                return too_many_requests();
            }
        }
        let (router, authentication) = match served.as_deref() {
            Some(Served::Running {
                router,
                authentication,
                ..
            }) => (router.clone(), authentication),
            Some(Served::Failed(reason)) if operator => {
                return refusal(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "LEDGER_NOT_SERVED",
                    format!("ledger \"{name}\" is not served: {reason}"),
                );
            }
            None if operator => {
                return refusal(
                    StatusCode::NOT_FOUND,
                    "NO_SUCH_LEDGER",
                    format!("this node serves no ledger named \"{name}\""),
                );
            }
            _ => return auth::unauthorized(),
        };
        if health
            && name != DEFAULT_LEDGER
            && !operator
            && authentication
                .authenticate(request.headers())
                .await
                .is_none()
        {
            return auth::unauthorized();
        }
        serve(router, name, path, request).await
    }

    /// Hand `request`, one of the calls made without a key (013's
    /// `/sign-in`, `/set-password`, `/sign-out`), to ledger `name`'s router
    /// as its path. Every such call is charged to the strangers' budget, per
    /// client, whatever its name: so a sign-in costs a stranger as much as
    /// a request with a wrong key, and a name made up buys none. A ledger not
    /// served answers what a refusal there answers, a sign-in only once it has
    /// checked a password as one there does (`Keyless::refused`), so a name
    /// cannot be probed, the operator's included.
    pub(crate) async fn dispatch_keyless(
        &self,
        name: &str,
        request: Request,
        call: crate::sign_in::Keyless,
    ) -> Response {
        let logged_name = if is_valid_ledger_name(name) {
            name
        } else {
            "-"
        };
        let allowed = tracing::info_span!("ledger", ledger = %logged_name).in_scope(|| {
            self.strangers
                .allow_request(peer_of(&request), request.headers())
        });
        if !allowed {
            return too_many_requests();
        }
        let served = if is_valid_ledger_name(name) {
            self.get(name).await
        } else {
            None
        };
        let Some(Served::Running { router, .. }) = served.as_deref() else {
            return call.refused().await;
        };
        serve(router.clone(), name, call.path(), request).await
    }
}

/// Serve `request` on ledger `name`'s `router` as `path`, the query kept.
async fn serve(router: Router, name: &str, path: &str, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    parts.uri = match rewrite(&parts.uri, path) {
        Some(uri) => uri,
        None => {
            warn!(uri = %parts.uri, "could not rewrite a ledger request's path");
            return StatusCode::BAD_REQUEST.into_response();
        }
    };
    let request = Request::from_parts(parts, body);
    match router
        .oneshot(request)
        .instrument(tracing::info_span!("ledger", ledger = %name))
        .await
    {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    }
}

/// `uri` with its path replaced by `path`, the query kept.
fn rewrite(uri: &Uri, path: &str) -> Option<Uri> {
    let path_and_query = match uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_owned(),
    };
    Uri::builder().path_and_query(path_and_query).build().ok()
}

/// A GraphQL-shaped refusal (the operator's view of a ledger not served;
/// since 011 unit 20 also the request timeout's 504).
pub(crate) fn refusal(status: StatusCode, code: &str, message: String) -> Response {
    let body = json!({ "errors": [{ "message": message, "extensions": { "code": code } }] });
    (status, Json(body)).into_response()
}

/// `/graphql`: the `default` ledger's.
pub(crate) async fn default_graphql(State(ledgers): State<Ledgers>, request: Request) -> Response {
    ledgers
        .dispatch(DEFAULT_LEDGER, "/graphql", request, false)
        .await
}

/// `/health`: the `default` ledger's.
pub(crate) async fn default_health(State(ledgers): State<Ledgers>, request: Request) -> Response {
    ledgers
        .dispatch(DEFAULT_LEDGER, "/health", request, true)
        .await
}

/// `/ledgers/<name>/graphql`.
pub(crate) async fn named_graphql(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    ledgers.dispatch(&name, "/graphql", request, false).await
}

/// `/ledger.bean`: the `default` ledger's clean file (011 unit 8a).
pub(crate) async fn default_ledger_file(
    State(ledgers): State<Ledgers>,
    request: Request,
) -> Response {
    ledgers
        .dispatch(DEFAULT_LEDGER, "/ledger.bean", request, false)
        .await
}

/// `/ledgers/<name>/ledger.bean` (011 unit 8a).
pub(crate) async fn named_ledger_file(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    ledgers
        .dispatch(&name, "/ledger.bean", request, false)
        .await
}

/// `/plaid/webhook`: the `default` ledger's Plaid webhooks.
pub(crate) async fn default_plaid_webhook(
    State(ledgers): State<Ledgers>,
    request: Request,
) -> Response {
    ledgers.plaid_webhook(DEFAULT_LEDGER, request).await
}

/// `/ledgers/<name>/plaid/webhook`.
pub(crate) async fn named_plaid_webhook(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    if !is_valid_ledger_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    ledgers.plaid_webhook(&name, request).await
}

/// `/ledgers/<name>/health`.
pub(crate) async fn named_health(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    ledgers.dispatch(&name, "/health", request, true).await
}

/// `/sign-in`: the `default` ledger's (013).
pub(crate) async fn default_sign_in(State(ledgers): State<Ledgers>, request: Request) -> Response {
    ledgers
        .dispatch_keyless(DEFAULT_LEDGER, request, Keyless::SignIn)
        .await
}

/// `/ledgers/<name>/sign-in`.
pub(crate) async fn named_sign_in(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    ledgers
        .dispatch_keyless(&name, request, Keyless::SignIn)
        .await
}

/// `/set-password`: the `default` ledger's (013).
pub(crate) async fn default_set_password(
    State(ledgers): State<Ledgers>,
    request: Request,
) -> Response {
    ledgers
        .dispatch_keyless(DEFAULT_LEDGER, request, Keyless::SetPassword)
        .await
}

/// `/ledgers/<name>/set-password`.
pub(crate) async fn named_set_password(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    ledgers
        .dispatch_keyless(&name, request, Keyless::SetPassword)
        .await
}

/// `/sign-out`: the `default` ledger's (013).
pub(crate) async fn default_sign_out(State(ledgers): State<Ledgers>, request: Request) -> Response {
    ledgers
        .dispatch_keyless(DEFAULT_LEDGER, request, Keyless::SignOut)
        .await
}

/// `/ledgers/<name>/sign-out`.
pub(crate) async fn named_sign_out(
    State(ledgers): State<Ledgers>,
    Path(name): Path<String>,
    request: Request<Body>,
) -> Response {
    ledgers
        .dispatch_keyless(&name, request, Keyless::SignOut)
        .await
}

/// A node serving `default` and `acme`, for tests here and in `request_log`.
#[cfg(test)]
pub(crate) mod test_node {
    use std::collections::HashSet;
    use std::sync::Arc;

    use axum::Router;
    use tower_http::cors::CorsLayer;

    use super::{Ledgers, Served};
    use crate::auth::{AccessSource, AuthenticationState};
    use crate::graphql::broadcast::TransactionBroadcast;
    use crate::graphql::{build_schema_with_access, SharedLedger};
    use crate::health::HealthState;
    use crate::rate_limit::RateLimiter;
    use crate::request_guard::RequestGuardState;

    pub(crate) const OPERATOR: &str = "operator-key-for-the-ledger-routing-tests-0123456789";

    /// A node serving `default` and `acme`, with `broken` refused at boot —
    /// each ledger with its own books and its own access list. Its ledgers'
    /// limiter and the router's are separate (as two `RateLimiter::graphql()`).
    pub(crate) fn node() -> (
        tempfile::TempDir,
        Router,
        SharedLedger,
        SharedLedger,
        Ledgers,
    ) {
        build(RateLimiter::graphql(), RateLimiter::graphql(), true)
    }

    /// [`node`] with auth off (a loopback node's), where every caller is the
    /// operator and none has a key (011 unit 2c).
    pub(crate) fn node_without_authentication() -> (
        tempfile::TempDir,
        Router,
        SharedLedger,
        SharedLedger,
        Ledgers,
    ) {
        build(RateLimiter::graphql(), RateLimiter::graphql(), false)
    }

    /// [`node`] as `main` builds one: the ledgers' limiter and the router's
    /// are clones of `limiter` (one trusted-proxy set, one L-37 flag).
    pub(crate) fn node_with(
        limiter: RateLimiter,
    ) -> (
        tempfile::TempDir,
        Router,
        SharedLedger,
        SharedLedger,
        Ledgers,
    ) {
        build(limiter.clone(), limiter, true)
    }

    /// Hold every request slot of ledger `name` (its next keyed request is
    /// answered 503 `LEDGER_BUSY`).
    pub(crate) async fn hold_every_slot(
        ledgers: &Ledgers,
        name: &str,
    ) -> tokio::sync::OwnedSemaphorePermit {
        let slots = match &*ledgers.get(name).await.expect("served") {
            Served::Running { slots, .. } => slots.clone(),
            Served::Failed(_) => panic!("{name} is served"),
        };
        let all = u32::try_from(ledgers.maximum_requests).expect("slots");
        slots.try_acquire_many_owned(all).expect("every slot")
    }

    fn build(
        ledgers_limiter: RateLimiter,
        limiter: RateLimiter,
        authentication_enabled: bool,
    ) -> (
        tempfile::TempDir,
        Router,
        SharedLedger,
        SharedLedger,
        Ledgers,
    ) {
        let directory = tempfile::tempdir().expect("tempdir");
        let ledgers = Ledgers::new(
            authentication_enabled,
            OPERATOR.to_owned(),
            64,
            ledgers_limiter,
        );
        let mut shared = Vec::new();
        for name in ["default", "acme"] {
            let service = ledger::service::LedgerService::boot(
                directory.path().join(format!("{name}.bean")),
                format!("{name}-node"),
            )
            .expect("boot");
            let ledger: SharedLedger = Arc::new(tokio::sync::RwLock::new(service));
            let access = AccessSource::new(ledger.clone(), None);
            let peer_registry = p2p::node::PeerRegistry::new();
            let schema = build_schema_with_access(
                ledger.clone(),
                TransactionBroadcast::new(),
                peer_registry.clone(),
                Arc::new(security::signing::DisabledSignatureProvider),
                false,
                None,
                Some(access.clone()),
                None,
                None,
                name,
            );
            let authentication = AuthenticationState {
                enabled: authentication_enabled,
                api_key: OPERATOR.to_owned(),
                access: Some(access),
            };
            let health = HealthState {
                ledger: ledger.clone(),
                peer_registry,
                authentication: authentication.clone(),
                finished_at: chrono::Utc::now(),
                version_to_strangers: false,
            };
            ledgers.insert_parts(name, schema, authentication, health, false);
            shared.push(ledger);
        }
        ledgers.by_name.try_write().expect("free").insert(
            "broken".to_owned(),
            Arc::new(Served::Failed("its ledger.json does not parse".to_owned())),
        );
        let guard = RequestGuardState {
            allowed_hosts: Arc::new(["127.0.0.1".to_owned()].into()),
            allowed_origins: Arc::new(HashSet::new()),
            tls_terminated: false,
        };
        let application = crate::build_application_with_limiter(
            ledgers.clone(),
            guard,
            CorsLayer::new(),
            false,
            limiter,
            None,
            crate::http_server::HttpServerSettings::default().request_timeout,
        );
        let acme = shared.pop().expect("acme");
        let default = shared.pop().expect("default");
        (directory, application, default, acme, ledgers)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::Router;
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use super::test_node::{node, OPERATOR};
    use super::Ledgers;
    use crate::auth::AuthenticationState;
    use crate::graphql::broadcast::TransactionBroadcast;
    use crate::graphql::SharedLedger;
    use crate::health::HealthState;
    use crate::rate_limit::RateLimiter;

    async fn send(
        application: &Router,
        method: &str,
        path: &str,
        key: Option<&str>,
        query: &str,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1")
            .header("content-type", "application/json");
        if let Some(key) = key {
            request = request.header("x-api-key", key);
        }
        let body = if method == "POST" {
            Body::from(json!({ "query": query }).to_string())
        } else {
            Body::empty()
        };
        let response = application
            .clone()
            .oneshot(request.body(body).expect("request"))
            .await
            .expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn post(
        application: &Router,
        path: &str,
        key: Option<&str>,
        query: &str,
    ) -> (StatusCode, Value) {
        send(application, "POST", path, key, query).await
    }

    fn grant(name: &str) -> String {
        format!(r#"mutation {{ grantAccess(name: "{name}", role: WRITE) {{ key }} }}"#)
    }

    /// 003: each request reaches its own ledger — an account opened through
    /// `/ledgers/acme/graphql` is in acme's books and not in the default
    /// ledger's, and the other way round — and a key from one ledger's access
    /// list gets 401 from the other; `/graphql` is the default ledger, as
    /// before.
    ///
    /// Bug-catch: route every name to the same ledger and one company's
    /// entries land in another's books, and its keys open the other's.
    #[tokio::test]
    async fn each_ledger_answers_with_its_own_books_and_keys() {
        let (_directory, application, default, acme, _) = node();
        let open = |account: &str| {
            format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#)
        };
        let (status, body) = post(
            &application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            &open("Assets:Acme"),
        )
        .await;
        assert!(
            status == StatusCode::OK && body["errors"].is_null(),
            "{body}"
        );
        let (status, body) = post(
            &application,
            "/graphql",
            Some(OPERATOR),
            &open("Assets:Home"),
        )
        .await;
        assert!(
            status == StatusCode::OK && body["errors"].is_null(),
            "{body}"
        );
        assert!(acme.read().await.accounts().is_open("Assets:Acme"));
        assert!(!acme.read().await.accounts().is_open("Assets:Home"));
        assert!(default.read().await.accounts().is_open("Assets:Home"));
        assert!(!default.read().await.accounts().is_open("Assets:Acme"));

        let (_, body) = post(
            &application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            &grant("Ana"),
        )
        .await;
        let acme_key = body["data"]["grantAccess"]["key"]
            .as_str()
            .expect("key")
            .to_owned();
        let (_, body) = post(&application, "/graphql", Some(OPERATOR), &grant("Bea")).await;
        let default_key = body["data"]["grantAccess"]["key"]
            .as_str()
            .expect("key")
            .to_owned();
        let read = "{ verify { ok } }";
        let (status, _) = post(&application, "/ledgers/acme/graphql", Some(&acme_key), read).await;
        assert_eq!(status, StatusCode::OK, "acme's key on acme");
        let (status, _) = post(&application, "/graphql", Some(&acme_key), read).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "acme's key on the default ledger"
        );
        let (status, _) = post(
            &application,
            "/ledgers/acme/graphql",
            Some(&default_key),
            read,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the default ledger's key on acme"
        );
        let (status, _) = post(&application, "/graphql", Some(&default_key), read).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// 003 step 3: a ledger serves at most `http.maxRequestsPerLedger`
    /// GraphQL requests at once — past it, 503 `LEDGER_BUSY` with
    /// `Retry-After` — while the node's other ledgers answer as usual; and the
    /// slots are counted after the key check, so a stranger still gets 401
    /// from a busy ledger, never a 503 that would say it exists.
    ///
    /// Bug-catch: share one set of slots across ledgers and one company's
    /// flood stops every company on the node.
    #[tokio::test]
    async fn a_busy_ledger_slows_only_itself() {
        let (_directory, application, _, _, ledgers) = node();
        let slots = match &*ledgers.get("acme").await.expect("acme") {
            super::Served::Running { slots, .. } => slots.clone(),
            super::Served::Failed(_) => panic!("acme is served"),
        };
        let held = slots
            .clone()
            .try_acquire_many_owned(64)
            .expect("every slot");
        let read = "{ verify { ok } }";
        let response = application
            .clone()
            .oneshot(
                Request::post("/ledgers/acme/graphql")
                    .header("host", "127.0.0.1")
                    .header("content-type", "application/json")
                    .header("x-api-key", OPERATOR)
                    .body(Body::from(json!({ "query": read }).to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["retry-after"], "1");
        let (status, _) = post(&application, "/graphql", Some(OPERATOR), read).await;
        assert_eq!(status, StatusCode::OK, "the other ledger is untouched");
        let (status, _) = post(&application, "/ledgers/acme/graphql", None, read).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a stranger still gets 401"
        );
        drop(held);
        let (status, _) = post(&application, "/ledgers/acme/graphql", Some(OPERATOR), read).await;
        assert_eq!(status, StatusCode::OK, "served again once a slot is free");
    }

    /// 003 step 3, the maintainer's choice: a client's GraphQL budget is per
    /// ledger it is accepted by — spending it on one company leaves it whole on
    /// another — while every caller no ledger accepts (no key, a wrong key, a
    /// name not served) shares one strangers' budget, so making names up buys
    /// nothing and a stranger's 429 is the same for a served name as for an
    /// unknown one.
    ///
    /// Bug-catch: one table for every ledger and an accountant's app working
    /// across forty companies shares one minute's budget among them all; choose
    /// the table by the name and a stranger can tell served names by which
    /// ones still answer 401 once the strangers' budget is spent.
    #[tokio::test]
    async fn the_rate_limit_is_per_client_and_ledger() {
        let (_directory, application, _, _, _) = node();
        let read = "{ verify { ok } }";
        // 011 unit 2c: the operator key is counted by who it is, at the
        // per-key budget; strangers by address, at the per-address one.
        let per_key = crate::rate_limit::GRAPHQL_KEY_RATE_LIMIT;
        let limit = crate::rate_limit::GRAPHQL_RATE_LIMIT;
        for _ in 0..per_key {
            let (status, _) = post(&application, "/graphql", Some(OPERATOR), read).await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, body) = post(&application, "/graphql", Some(OPERATOR), read).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        let (status, _) = post(&application, "/ledgers/acme/graphql", Some(OPERATOR), read).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the same client's budget on another ledger"
        );

        for index in 0..limit {
            let (status, _) = post(
                &application,
                &format!("/ledgers/made-up-{index}/graphql"),
                None,
                read,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _) = post(&application, "/ledgers/another-made-up/graphql", None, read).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "made-up names share one budget"
        );
        // Review: and a served name, asked without a key, is charged to the
        // same strangers' budget — 429 like the made-up ones, not a fresh
        // budget's 401 that would say the name is served.
        for path in ["/ledgers/acme/graphql", "/graphql"] {
            let (status, _) = post(&application, path, None, read).await;
            assert_eq!(
                status,
                StatusCode::TOO_MANY_REQUESTS,
                "{path} without a key"
            );
        }
        let (status, _) = post(&application, "/ledgers/acme/graphql", Some(OPERATOR), read).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the ledger's own callers keep theirs"
        );
    }

    /// A POST of `query` to `path` from `peer`, with `key`.
    async fn post_from(
        application: &Router,
        path: &str,
        key: Option<&str>,
        query: &str,
        peer: [u8; 4],
    ) -> StatusCode {
        let mut request = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "127.0.0.1")
            .header("content-type", "application/json");
        if let Some(key) = key {
            request = request.header("x-api-key", key);
        }
        let mut request = request
            .body(Body::from(json!({ "query": query }).to_string()))
            .expect("request");
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                peer, 40_000,
            ))));
        application
            .clone()
            .oneshot(request)
            .await
            .expect("response")
            .status()
    }

    /// 011 unit 2c: a caller the ledger accepts is counted by who it is, at
    /// the per-key budget, whatever address it uses: Ana and Bea behind one
    /// office address each get the whole of theirs, and Ana from a second
    /// address is still Ana. A wrong key from that same address is a
    /// stranger's, counted per address at the per-address budget, and
    /// spending it leaves Bea's whole.
    ///
    /// Bug-catch: WU-R38 (a known caller charged by address again), WU-R39
    /// (by identity, at the per-address budget), WU-R40 (a ledger's table
    /// losing the per-key budget its template has).
    #[tokio::test]
    async fn each_key_has_its_own_budget_whatever_address_it_uses() {
        let (_directory, application, _, _, _) = node();
        let path = "/ledgers/acme/graphql";
        let key = |body: Value| {
            body["data"]["grantAccess"]["key"]
                .as_str()
                .expect("key")
                .to_owned()
        };
        let (_, ana) = post(&application, path, Some(OPERATOR), &grant("Ana")).await;
        let (_, bea) = post(&application, path, Some(OPERATOR), &grant("Bea")).await;
        let (ana, bea) = (key(ana), key(bea));
        let read = "{ verify { ok } }";
        let office = [203, 0, 113, 7];
        let home = [198, 51, 100, 9];

        for count in 0..crate::rate_limit::GRAPHQL_KEY_RATE_LIMIT {
            let status = post_from(&application, path, Some(&ana), read, office).await;
            assert_eq!(status, StatusCode::OK, "Ana's request {count}");
        }
        let status = post_from(&application, path, Some(&ana), read, office).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "Ana's budget spent");
        let status = post_from(&application, path, Some(&ana), read, home).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "Ana from home is still Ana"
        );
        let status = post_from(&application, path, Some(&bea), read, office).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "Bea's own budget, at the same office"
        );

        for count in 0..crate::rate_limit::GRAPHQL_RATE_LIMIT {
            let status = post_from(&application, path, Some("not-a-key"), read, office).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "a wrong key, {count}");
        }
        let status = post_from(&application, path, Some("not-a-key"), read, office).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the office address's stranger budget spent"
        );
        let status = post_from(&application, path, Some(&bea), read, office).await;
        assert_eq!(status, StatusCode::OK, "and Bea's is not touched by it");
    }

    /// 011 unit 2c: on a node with auth off (loopback only) every caller is
    /// the operator and none has a key, so callers stay counted per address,
    /// at the per-address budget, as before: one address spending its budget
    /// leaves another's whole.
    ///
    /// Bug-catch: WU-R41 (auth off counted as one operator key, so every
    /// caller on the node shares one budget).
    #[tokio::test]
    async fn with_authentication_off_callers_stay_counted_per_address() {
        let (_directory, application, _, _, _) = super::test_node::node_without_authentication();
        let path = "/ledgers/acme/graphql";
        let read = "{ verify { ok } }";
        let first = [127, 0, 0, 1];
        let second = [127, 0, 0, 2];
        for count in 0..crate::rate_limit::GRAPHQL_RATE_LIMIT {
            let status = post_from(&application, path, None, read, first).await;
            assert_eq!(status, StatusCode::OK, "request {count}");
        }
        let status = post_from(&application, path, None, read, first).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the first address's budget"
        );
        let status = post_from(&application, path, None, read, second).await;
        assert_eq!(status, StatusCode::OK, "another address's own");
    }

    /// 003: a folder ledger's limiter tracks fewer clients than the config
    /// file's ledger's, which keeps the full table it always had.
    ///
    /// Bug-catch: give every ledger a full table and a flood of addresses
    /// across 100 ledgers holds 100 of them.
    #[tokio::test]
    async fn a_folder_ledgers_limiter_is_smaller() {
        let (_directory, _application, _, _, ledgers) = node();
        let maximum_buckets = |served: &super::Served| match served {
            super::Served::Running { limiter, .. } => limiter.maximum_buckets(),
            super::Served::Failed(_) => 0,
        };
        let acme = ledgers.get("acme").await.expect("acme");
        let default = ledgers.get("default").await.expect("default");
        assert_eq!(
            maximum_buckets(&acme),
            crate::rate_limit::LEDGER_MAXIMUM_BUCKETS
        );
        assert!(maximum_buckets(&default) > crate::rate_limit::LEDGER_MAXIMUM_BUCKETS);
    }

    /// Review I-1: a refusal recorded under a name already served — a folder
    /// named `default` beside the config file's ledger — never replaces the
    /// served ledger, and a second ledger of a served name is handed back.
    ///
    /// Bug-catch: let the refusal overwrite the entry and the running ledger
    /// is orphaned — unreachable, its lock released, its tasks still writing.
    #[tokio::test]
    async fn a_refusal_never_replaces_a_served_ledger() {
        let ledgers = Ledgers::new(true, OPERATOR.to_owned(), 64, RateLimiter::graphql());
        let directory = tempfile::tempdir().expect("tempdir");
        let service =
            ledger::service::LedgerService::boot(directory.path().join("x.bean"), "x".to_owned())
                .expect("boot");
        let ledger: SharedLedger = Arc::new(tokio::sync::RwLock::new(service));
        let authentication = AuthenticationState {
            enabled: true,
            api_key: OPERATOR.to_owned(),
            access: None,
        };
        let schema = crate::graphql::build_schema_with_service(
            ledger.clone(),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            Arc::new(security::signing::DisabledSignatureProvider),
            false,
            None,
        );
        let health = HealthState {
            ledger,
            peer_registry: p2p::node::PeerRegistry::new(),
            authentication: authentication.clone(),
            finished_at: chrono::Utc::now(),
            version_to_strangers: false,
        };
        ledgers.insert_parts("default", schema, authentication, health, false);
        ledgers
            .insert_failed("default", "a folder named default".to_owned())
            .await;
        assert!(matches!(
            *ledgers.get("default").await.expect("held"),
            super::Served::Running { .. }
        ));
        assert_eq!(ledgers.running_count().await, 1);
    }

    /// 009, L-158: a ledger name the node could never serve never reaches a log
    /// line. `/ledgers/x%0A…/graphql` with `X-Forwarded-For` from a peer not
    /// in `trustedProxies` fires the L-37 warning inside `dispatch`'s
    /// rate-limit span, and that span shows the ledger as `-`: the decoded
    /// newline cannot start a forged line (M-41). Every line captured is the
    /// node's own `WARN`, the span's among them.
    ///
    /// Bug-catch: give the span the unchecked, decoded name again (NL-R14)
    /// and the warning's line ends at `ledger{ledger=x`, the forged text
    /// starting a line of its own.
    #[tokio::test]
    async fn an_invalid_name_never_reaches_the_dispatch_span() {
        let (_directory, application, _, _, _) = node();
        let forged = "2026-11-16T00:00:00.000000Z ERROR gl_node: forged";
        let path = format!("/ledgers/x%0A{}/graphql", forged.replace(' ', "%20"));
        let request = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "127.0.0.1")
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.9")
            .body(Body::from(
                json!({ "query": "{ verify { ok } }" }).to_string(),
            ))
            .expect("request");
        let (response, logged) =
            crate::test_support::capture_warnings_async(application.oneshot(request)).await;
        assert_eq!(
            response.expect("response").status(),
            StatusCode::UNAUTHORIZED
        );
        assert!(
            logged.contains("trustedProxies"),
            "the L-37 warning fired: {logged}"
        );
        assert!(
            logged
                .lines()
                .any(|line| line.contains("ledger{ledger=-}: gl_node::rate_limit")),
            "the warning in dispatch's span: {logged}"
        );
        for line in logged.lines() {
            assert!(!line.starts_with(forged), "a forged line: {logged}");
            assert!(line.contains(" WARN "), "not the node's own line: {line}");
        }
    }

    /// 003: a ledger this node does not serve — unknown, refused at boot, or
    /// no ledger name at all — answers exactly as a wrong key does (401) to
    /// anyone but the operator, who is told which (404, 503); and a named
    /// ledger's `/health` needs a key that ledger accepts, while `/health`
    /// stays open as before.
    ///
    /// Bug-catch: answer 404 to everyone and a stranger can list which
    /// companies a node serves, name by name.
    #[tokio::test]
    async fn a_ledger_not_served_is_told_only_to_the_operator() {
        let (_directory, application, _, _, _) = node();
        let (_, body) = post(
            &application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            &grant("Ana"),
        )
        .await;
        let acme_key = body["data"]["grantAccess"]["key"]
            .as_str()
            .expect("key")
            .to_owned();
        let read = "{ verify { ok } }";
        for path in [
            "/ledgers/nope/graphql",
            "/ledgers/broken/graphql",
            "/ledgers/Bad.Name/graphql",
        ] {
            for key in [
                None,
                Some("wrong-key-0123456789abcdef"),
                Some(acme_key.as_str()),
            ] {
                let (status, body) = post(&application, path, key, read).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} {key:?}: {body}");
                assert_eq!(body["errors"][0]["extensions"]["code"], "UNAUTHORIZED");
            }
        }
        for (path, status, code) in [
            (
                "/ledgers/nope/graphql",
                StatusCode::NOT_FOUND,
                "NO_SUCH_LEDGER",
            ),
            (
                "/ledgers/Bad.Name/graphql",
                StatusCode::NOT_FOUND,
                "NO_SUCH_LEDGER",
            ),
            (
                "/ledgers/broken/graphql",
                StatusCode::SERVICE_UNAVAILABLE,
                "LEDGER_NOT_SERVED",
            ),
        ] {
            let (got, body) = post(&application, path, Some(OPERATOR), read).await;
            assert_eq!(got, status, "{path}: {body}");
            assert_eq!(body["errors"][0]["extensions"]["code"], code);
        }

        let health = |key: Option<&'static str>| {
            let application = application.clone();
            async move {
                send(&application, "GET", "/ledgers/acme/health", key, "")
                    .await
                    .0
            }
        };
        assert_eq!(health(None).await, StatusCode::UNAUTHORIZED, "a stranger");
        assert_eq!(health(Some(OPERATOR)).await, StatusCode::OK);
        let (status, _) = send(
            &application,
            "GET",
            "/ledgers/acme/health",
            Some(&acme_key),
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "acme's own key");
        let (status, _) = send(
            &application,
            "GET",
            "/ledgers/nope/health",
            Some(OPERATOR),
            "",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = send(&application, "GET", "/health", None, "").await;
        assert_eq!(status, StatusCode::OK, "/health stays open");
    }

    /// `GET path` with `key`: the status, the two headers a download carries,
    /// and the body as text.
    async fn download(
        application: &Router,
        path: &str,
        key: Option<&str>,
    ) -> (StatusCode, Option<String>, Option<String>, String) {
        let mut request = Request::builder()
            .method("GET")
            .uri(path)
            .header("host", "127.0.0.1");
        if let Some(key) = key {
            request = request.header("x-api-key", key);
        }
        let response = application
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let status = response.status();
        let header = |name: axum::http::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let content_type = header(axum::http::header::CONTENT_TYPE);
        let disposition = header(axum::http::header::CONTENT_DISPOSITION);
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            content_type,
            disposition,
            String::from_utf8(bytes.to_vec()).expect("utf-8"),
        )
    }

    /// 011 unit 8a: a read key downloads its company's books as a clean
    /// Beancount file at `/ledgers/<name>/ledger.bean`, as an attachment
    /// named after the company: an account opened earlier has one `open`,
    /// at the earlier date, with the metadata `updateAccount` gave it; no
    /// envelope key and no access record. No key, a wrong key and another
    /// company's key are refused (401) with nothing of the file; the
    /// `default` company's is at `/ledger.bean`. It is titled with the
    /// company's name, then its label once it has one (the UI's item 24).
    ///
    /// Bug-catch: WU-R223 (the download outside the company's key check),
    /// WU-R224 (the node's own file served, envelopes and both `open`s in it),
    /// WU-R290 (the label not looked at).
    #[tokio::test]
    async fn a_read_key_downloads_its_companys_clean_file() {
        let (_directory, application, _default, _acme, _ledgers) = node();
        for query in [
            r#"mutation { openAccount(name: "Assets:Bank", date: "2026-02-01") }"#,
            r#"mutation { openAccount(name: "Income:Sales", date: "2026-01-01") }"#,
            r#"mutation { openAccountEarlier(name: "Assets:Bank", date: "2026-01-01") }"#,
            r#"mutation { updateAccount(name: "Assets:Bank", metadata: [{ key: "ui-type", value: "bank" }]) }"#,
            r#"mutation { appendTransaction(input: { date: "2026-01-15", narration: "Sale", postings: [
                { account: "Assets:Bank", amount: { number: "10", currency: "USD" } },
                { account: "Income:Sales", amount: { number: "-10", currency: "USD" } } ] }) { txid } }"#,
        ] {
            let (status, body) =
                post(&application, "/ledgers/acme/graphql", Some(OPERATOR), query).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body["errors"].is_null(), "{body}");
        }
        let (_, body) = post(
            &application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            r#"mutation { grantAccess(name: "viewer", role: READ) { key } }"#,
        )
        .await;
        let read_key = body["data"]["grantAccess"]["key"]
            .as_str()
            .unwrap_or_else(|| panic!("a read key: {body}"))
            .to_owned();

        let (status, content_type, disposition, text) =
            download(&application, "/ledgers/acme/ledger.bean", Some(&read_key)).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(content_type.as_deref(), Some("text/plain; charset=utf-8"));
        assert_eq!(
            disposition.as_deref(),
            Some(r#"attachment; filename="acme.bean""#)
        );
        let opens: Vec<&str> = text
            .lines()
            .filter(|line| line.contains(" open Assets:Bank"))
            .collect();
        assert_eq!(opens, ["2026-01-01 open Assets:Bank"], "{text}");
        assert!(text.contains(r#"ui-type: "bank""#), "{text}");
        assert!(text.contains("Sale"), "{text}");
        assert!(
            !text.contains("openledger-"),
            "no envelope, no node record: {text}"
        );
        assert!(
            text.starts_with(
                "option \"title\" \"acme\"\noption \"operating_currency\" \"USD\"\n\n"
            ),
            "{text}"
        );
        let (_, body) = post(
            &application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            r#"mutation { setLabel(label: "Acme \"Plumbing\" LLC") }"#,
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
        let (_, _, _, text) =
            download(&application, "/ledgers/acme/ledger.bean", Some(&read_key)).await;
        assert!(
            text.starts_with(r#"option "title" "Acme \"Plumbing\" LLC""#),
            "{text}"
        );

        for key in [None, Some("not-a-key")] {
            let (status, _, _, text) =
                download(&application, "/ledgers/acme/ledger.bean", key).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{key:?}");
            assert!(!text.contains("Assets:Bank"), "{key:?}: {text}");
        }
        let (status, _, _, _) = download(&application, "/ledger.bean", Some(&read_key)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "acme's key, default's file"
        );

        let (status, _, disposition, _) =
            download(&application, "/ledger.bean", Some(OPERATOR)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            disposition.as_deref(),
            Some(r#"attachment; filename="default.bean""#)
        );
        // Behind the installer's proxy, which forwards `/ledgers/*` only.
        let (status, _, disposition, _) =
            download(&application, "/ledgers/default/ledger.bean", Some(OPERATOR)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            disposition.as_deref(),
            Some(r#"attachment; filename="default.bean""#)
        );
    }

    /// 014 unit 1: the download has the books as they are now: an entry
    /// another server deleted isn't in it, nor is its reversal.
    ///
    /// Bug-catch: CO-R22 (the download made from every record).
    #[tokio::test]
    async fn a_deleted_entry_is_not_in_the_download() {
        let (_directory, application, _default, acme, _ledgers) = node();
        for query in [
            r#"mutation { openAccount(name: "Assets:Bank", date: "2026-01-01") }"#,
            r#"mutation { openAccount(name: "Income:Sales", date: "2026-01-01") }"#,
            r#"mutation { appendTransaction(input: { date: "2026-01-15", narration: "Sale", postings: [
                { account: "Assets:Bank", amount: { number: "10", currency: "USD" } },
                { account: "Income:Sales", amount: { number: "-10", currency: "USD" } } ] }) { txid } }"#,
        ] {
            let (_, body) =
                post(&application, "/ledgers/acme/graphql", Some(OPERATOR), query).await;
            assert!(body["errors"].is_null(), "{body}");
        }
        let (_, _, _, text) =
            download(&application, "/ledgers/acme/ledger.bean", Some(OPERATOR)).await;
        assert!(text.contains("Sale\""), "{text}");
        {
            let mut service = acme.write().await;
            let journal = service.read_model().journal(None, None, None, 1, 0);
            let sale = journal[0].transaction_identifier.clone();
            let mut reversal = ledger::corrections::reversal_of(
                &journal[0].transaction,
                &sale,
                None,
                &[],
                "2026-12-08T10:00:00Z",
            );
            for (key, value) in [
                ("openledger-author", "peer-remote"),
                ("openledger-lamport", "20"),
                ("openledger-parents", &sale),
            ] {
                reversal.metadata.insert(key.to_owned(), value.to_owned());
            }
            service
                .insert_remote_directive(ledger::model::Directive::Transaction(reversal))
                .expect("a peer's delete");
        }
        let (status, _, _, text) =
            download(&application, "/ledgers/acme/ledger.bean", Some(OPERATOR)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(text.contains(" open Assets:Bank"), "{text}");
        assert!(!text.contains(" * "), "{text}");
    }
}
