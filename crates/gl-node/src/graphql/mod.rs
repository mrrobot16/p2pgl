pub mod access;
pub mod account;
pub mod bank_inbox;
mod bank_matching;
#[cfg(test)]
mod bank_matching_tests;
#[cfg(test)]
mod bank_return_tests;
mod bank_returns;
#[cfg(test)]
mod batch_tests;
pub mod batches;
pub mod broadcast;
#[cfg(test)]
mod cash_flow_tests;
pub mod chart;
#[cfg(test)]
mod chart_tests;
mod cleared;
#[cfg(test)]
mod cleared_tests;
#[cfg(test)]
mod closed_period_exception_tests;
#[cfg(test)]
mod closed_period_tests;
mod closing;
#[cfg(test)]
mod correction_tests;
mod corrections;
#[cfg(test)]
mod entry_tests;
#[cfg(test)]
mod fiscal_year_tests;
pub mod grouped_report;
#[cfg(test)]
mod import_again_tests;
#[cfg(test)]
mod import_tests;
pub mod imports;
pub mod inputs;
pub mod logins;
mod match_candidates;
pub mod me;
pub mod mutation;
pub mod plaid;
mod possible_duplicates;
#[cfg(test)]
mod published_schema;
pub mod query;
mod reconciliation;
mod reconciliation_history;
#[cfg(test)]
mod reconciliation_history_tests;
#[cfg(test)]
mod reconciliation_tests;
#[cfg(test)]
mod reconciliation_undo_tests;
pub mod record;
pub mod register;
#[cfg(test)]
mod report_periods_tests;
pub(crate) mod request_shape;
pub mod scalars;
#[cfg(test)]
mod statement_tests;
pub mod statements;
pub mod subscription;
pub mod types;

use std::sync::Arc;

use async_graphql::http::GraphiQLSource;
use async_graphql::Schema;
use async_graphql_axum::{GraphQLRequest, GraphQLResponse};
use axum::extract::State;
use axum::response::{Html, IntoResponse};
use tokio::sync::RwLock;

use broadcast::TransactionBroadcast;
use ledger::service::LedgerService;
use mutation::MutationRoot;
use query::QueryRoot;
use subscription::SubscriptionRoot;

use crate::request_log::{RequestNote, RootFields};

/// Shared ledger state — `Arc<RwLock<LedgerService>>` for concurrent access.
///
/// Per §3.5: writes serialize through the write lock; reads use the read lock
/// and proceed concurrently.
pub type SharedLedger = Arc<RwLock<LedgerService>>;

/// The complete GraphQL schema type.
pub type ApplicationSchema = Schema<QueryRoot, MutationRoot, SubscriptionRoot>;

/// Maximum selection-set depth (M-7).
pub const GRAPHQL_MAXIMUM_DEPTH: usize = 16;

/// Maximum query complexity (M-7).
pub const GRAPHQL_MAXIMUM_COMPLEXITY: usize = 4096;

/// Complexity weight for fields that scan the whole ledger/DAG under a lock, or
/// rewrite and fsync the whole ledger file (M-1). Every GraphQL field defaults
/// to a weight of 1, so without this a single request could alias a heavyweight
/// field thousands of times within the depth limit (e.g. `{ a: verify{ok}
/// b: verify{ok} … }`) and pin CPU — or batch thousands of mutations. At this
/// weight the 4096 budget admits at most 8 such fields per request, while still
/// leaving room for one of every report in a dashboard call.
pub(crate) const HEAVY_RESOLVER_COMPLEXITY: usize = 512;

/// A heavy field's weight covers a selection of one field fewer than this.
const SELECTION_SHARES: usize = 64;

/// A heavy field's complexity: `weight`, or more for a selection of over 63
/// fields, each then a 64th of `weight` (011 unit 7c; M-45's rule for
/// `journal`).
///
/// A constant complexity replaces its children's, so the selection is free: one
/// request repeats a report's rows under aliases until the node is out of
/// memory. No field offers more than 63 fields, so an ordinary
/// request weighs `weight`.
pub(crate) fn selection_weight(weight: usize, child_complexity: usize) -> usize {
    weight.max((weight / SELECTION_SHARES).saturating_mul(child_complexity.saturating_add(1)))
}

/// A ledger endpoint's schema before its data: what every ledger serves, and
/// what `docs/api/schema.graphql` publishes (011, `published_schema`).
fn schema_builder(
    enable_introspection: bool,
) -> async_graphql::SchemaBuilder<QueryRoot, MutationRoot, SubscriptionRoot> {
    // 002-users-and-roles: every schema judges the caller's role before
    // anything runs (deny by default; `crate::access_control`).
    let mut builder = Schema::build(QueryRoot, MutationRoot, SubscriptionRoot)
        .limit_depth(GRAPHQL_MAXIMUM_DEPTH)
        .limit_complexity(GRAPHQL_MAXIMUM_COMPLEXITY)
        // Before the others, which read the request it passes (011 unit 7c).
        .extension(request_shape::RequestShape)
        .extension(crate::access_control::AccessControl)
        // After AccessControl: it reads what a request runs before the role
        // is judged, so a refused request's line says what it asked (010).
        .extension(crate::request_log::LogFields);
    if !enable_introspection {
        builder = builder.disable_introspection();
    }
    builder
}

/// Channel used to announce locally inserted directives on the gossip topic (R1).
pub type GossipSender = tokio::sync::mpsc::Sender<ledger::model::Directive>;

/// Tests' schema: [`build_schema_with_access`] with no access list.
#[cfg(test)]
pub fn build_schema_with_service(
    ledger: SharedLedger,
    broadcast: TransactionBroadcast,
    peer_registry: p2p::node::PeerRegistry,
    signer: std::sync::Arc<dyn security::signing::SignatureProvider>,
    enable_introspection: bool,
    gossip_sender: Option<GossipSender>,
) -> ApplicationSchema {
    build_schema_with_access(
        ledger,
        broadcast,
        peer_registry,
        signer,
        enable_introspection,
        gossip_sender,
        None,
        None,
        None,
        crate::config::DEFAULT_LEDGER,
    )
}

/// Build the async-graphql schema with the live ledger service.
///
/// Injects `SharedLedger`, `TransactionBroadcast`, `PeerRegistry`,
/// `SignatureProvider` and the access list the admin API manages
/// (`crate::graphql::access`) into the schema data so resolvers can access
/// them via `context.data_unchecked::<T>()`. A node that does not sign has no
/// access list, and refuses the admin API.
///
/// Introspection is enabled only when GraphiQL is on (loopback playground).
// One parameter per piece of schema data, as the call sites read best;
// eight since the Plaid service (007), nine with the ledger's name (011),
// ten with its peers (011 unit 15).
#[allow(clippy::too_many_arguments)]
pub fn build_schema_with_access(
    ledger: SharedLedger,
    broadcast: TransactionBroadcast,
    peer_registry: p2p::node::PeerRegistry,
    signer: std::sync::Arc<dyn security::signing::SignatureProvider>,
    enable_introspection: bool,
    gossip_sender: Option<GossipSender>,
    access: Option<crate::auth::AccessSource>,
    plaid: Option<std::sync::Arc<crate::plaid::PlaidService>>,
    mesh_peers: Option<crate::mesh_peers::MeshPeers>,
    ledger_name: &str,
) -> ApplicationSchema {
    let mut builder = schema_builder(enable_introspection)
        .data(ledger)
        .data(me::LedgerName(ledger_name.to_owned()))
        .data(broadcast)
        .data(peer_registry)
        .data(signer);
    if let Some(sender) = gossip_sender {
        builder = builder.data(sender);
    }
    if let Some(access) = access {
        builder = builder.data(access);
    }
    if let Some(plaid) = plaid {
        builder = builder.data(plaid);
    }
    if let Some(mesh_peers) = mesh_peers {
        builder = builder.data(mesh_peers);
    }
    builder.finish()
}

/// Build the schema without a ledger service (for tests / introspection only).
///
/// Queries and mutations that need the ledger will return INTERNAL errors.
#[cfg(test)]
pub fn build_schema() -> ApplicationSchema {
    schema_builder(true).finish()
}

/// Tests run the schema without the HTTP layer, so they attach the caller the
/// middleware would: the operator. The schema itself has no fallback — a
/// request with no caller is refused (`crate::access_control`).
#[cfg(test)]
pub(crate) trait ExecuteAsOperator {
    async fn execute_as_operator(
        &self,
        request: impl Into<async_graphql::Request>,
    ) -> async_graphql::Response;
}

#[cfg(test)]
impl ExecuteAsOperator for ApplicationSchema {
    async fn execute_as_operator(
        &self,
        request: impl Into<async_graphql::Request>,
    ) -> async_graphql::Response {
        self.execute(
            request
                .into()
                .data(crate::access_control::Caller::operator()),
        )
        .await
    }
}

/// Handler for `POST /graphql` — execute a GraphQL request.
///
/// The caller the auth middleware authenticated rides along as request data,
/// for [`crate::access_control::AccessControl`] to judge; a request that
/// reached here without one is refused there.
///
/// 009: the answer carries a [`RequestNote`]: who asked, the operation's
/// name, what ran (010) and the count of errors, for its request line.
pub async fn graphql_handler(
    State(schema): State<ApplicationSchema>,
    caller: Option<axum::Extension<crate::access_control::Caller>>,
    request: GraphQLRequest,
) -> axum::response::Response {
    let mut request = request.into_inner().data(types::NamesSnapshot::default());
    let caller = caller.map(|axum::Extension(caller)| caller);
    let operation_name = request.operation_name.clone();
    let fields = RootFields::new(operation_name.as_deref());
    request = request.data(fields.clone());
    if let Some(caller) = &caller {
        request = request.data(caller.clone());
    }
    let (errors, response) = off_the_workers(&REQUEST_THREADS, async move {
        let response = schema.execute(request).await;
        let errors = response.errors.len();
        (errors, GraphQLResponse::from(response).into_response())
    })
    .await;
    // Only with a caller (review): without one — never, behind auth — the
    // line says `user=-`, as for any answer nobody behind a key made.
    match &caller {
        Some(caller) => RequestNote::new(Some(caller), operation_name.as_deref(), errors)
            .with_fields(&fields)
            .attach(response),
        None => response,
    }
}

/// How many company requests run on the blocking pool at once (011 unit 18):
/// half its 512 threads. A request there holds its thread while it waits
/// too — for its ledger's lock, for a commit — and what it waits on needs
/// the same pool: a commit's write, the `.bean` poller, Plaid's address
/// lookups. Past this many, a request waits its turn without a thread.
const MAXIMUM_REQUEST_THREADS: usize = 256;

/// The node's [`MAXIMUM_REQUEST_THREADS`], shared by every ledger.
static REQUEST_THREADS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(MAXIMUM_REQUEST_THREADS);

/// Run `future` — a request's execution and the building of its answer — on
/// a thread of the runtime's blocking pool, not an async worker (011 unit 18,
/// the UI's gap 18), once `threads` has room. A long read is CPU work with no
/// await to yield at: on a worker it held that worker, and the tasks waiting
/// on it — another request's new connection among them, which no other
/// worker can take — waited until it ended. Dropping the returned future (the
/// request timeout, a client gone) stops `future` at its next await, as when
/// it ran here; its place in `threads` is given back once it has stopped. On
/// a current-thread runtime (tests) it runs here, as before.
async fn off_the_workers<F>(threads: &'static tokio::sync::Semaphore, future: F) -> F::Output
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    use tracing::Instrument;
    let handle = tokio::runtime::Handle::current();
    if handle.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
        return future.await;
    }
    let place = threads
        .acquire()
        .await
        .expect("the request threads are never closed");
    let (_stop_when_dropped, stopped) = tokio::sync::oneshot::channel::<()>();
    let future = future.instrument(tracing::Span::current());
    let joined = tokio::task::spawn_blocking(move || {
        let _place = place;
        handle.block_on(async move {
            tokio::select! {
                output = future => Some(output),
                _ = stopped => None,
            }
        })
    })
    .await;
    match joined {
        Ok(output) => output.expect("stopped only once this future is dropped"),
        // A panic in the request goes on as it would have here; the other
        // error, a blocking task cancelled before it ran, only happens as the
        // runtime shuts down.
        Err(error) => match error.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(error) => panic!("the request did not run: {error}"),
        },
    }
}

/// The GraphiQL release as a string literal, so the asset URLs below can be
/// built from it at compile time (`concat!` takes literals, not consts).
macro_rules! graphiql_version {
    () => {
        "4.1.2"
    };
}

/// The exact GraphiQL release the explorer page loads (L-66).
///
/// async-graphql 7.2.1's default is `"4"`, a floating major: `unpkg.com`
/// resolved `graphiql@4/graphiql.min.js` to whatever 4.x was newest at the
/// moment an operator opened the tab (4.1.2 on 2026-09-23, the value pinned
/// here, so pinning changed nothing an operator sees). The GraphiQL tab is a
/// same-origin, unauthenticated session on the node — on a loopback bind with
/// auth off it can run every mutation — so the code it runs should be one
/// reviewed release, not "the latest one".
///
/// Since T78 every asset the page loads is also held to a Subresource
/// Integrity hash ([`PINNED_ASSETS`]), so a CDN that serves other bytes at
/// these URLs is refused by the browser rather than run.
pub const GRAPHIQL_VERSION: &str = graphiql_version!();

/// One external asset of the explorer page, pinned (L-66, T78).
struct PinnedAsset {
    /// The URL `GraphiQLSource`'s template references (async-graphql 7.2.1,
    /// `src/http/graphiql_v2_source.hbs:28-35, 47`).
    template_url: &'static str,
    /// The exact URL the page loads instead: an exact version and, for
    /// React, the **production** build (the template loads the development
    /// builds of a floating `@18`).
    url: &'static str,
    /// `sha384-<base64>` of the bytes at `url`. Obtained once, on 2026-09-23,
    /// with `curl -sS <url> | openssl dgst -sha384 -binary | openssl base64
    /// -A`; `unpkg.com` and `cdn.jsdelivr.net/npm/` served identical bytes.
    /// npm versions are immutable, so a different hash means different bytes
    /// — which is the point.
    integrity: &'static str,
}

/// Every external script and stylesheet of the explorer page (L-66, T78).
///
/// To move a version: change the URL, fetch it, recompute the hash as
/// [`PinnedAsset::integrity`] says, and run
/// `graphql::tests::test_graphiql_page_loads_only_pinned_assets_with_integrity`.
const PINNED_ASSETS: [PinnedAsset; 4] = [
    PinnedAsset {
        template_url: "https://unpkg.com/react@18/umd/react.development.js",
        url: "https://unpkg.com/react@18.3.1/umd/react.production.min.js",
        integrity: "sha384-DGyLxAyjq0f9SPpVevD6IgztCFlnMF6oW/XQGmfe+IsZ8TqEiDrcHkMLKI6fiB/Z",
    },
    PinnedAsset {
        template_url: "https://unpkg.com/react-dom@18/umd/react-dom.development.js",
        url: "https://unpkg.com/react-dom@18.3.1/umd/react-dom.production.min.js",
        integrity: "sha384-gTGxhz21lVGYNMcdJOyq01Edg0jhn/c22nsx0kyqP0TxaV5WVdsSH1fSDUf5YJj1",
    },
    PinnedAsset {
        template_url: concat!(
            "https://unpkg.com/graphiql@",
            graphiql_version!(),
            "/graphiql.min.css"
        ),
        url: concat!(
            "https://unpkg.com/graphiql@",
            graphiql_version!(),
            "/graphiql.min.css"
        ),
        integrity: "sha384-1el1QShFBnnXTx9x/Cprg82hZWKt0ry29OAYIXt05swbi0KcZDFoj0CWguMpopJr",
    },
    PinnedAsset {
        template_url: concat!(
            "https://unpkg.com/graphiql@",
            graphiql_version!(),
            "/graphiql.min.js"
        ),
        url: concat!(
            "https://unpkg.com/graphiql@",
            graphiql_version!(),
            "/graphiql.min.js"
        ),
        integrity: "sha384-9XdHu7ajgGJziD4J1zNBKQ842Q/+zZfDv+ib1eMhZWBH6hPAs806x+Jbcf0yNO6B",
    },
];

/// The template's favicon, a third origin (`graphql.org`) the page contacted
/// on every load (L-66). Stripped: the browser falls back to the node's own
/// `/favicon.ico`, which is simply absent.
const TEMPLATE_FAVICON_URL: &str = "https://graphql.org/favicon.ico";

/// Handler for `GET /graphql` — serve the GraphiQL interactive explorer.
pub async fn graphiql_handler() -> impl IntoResponse {
    Html(graphiql_page())
}

/// The explorer page: GraphiQL pinned to [`GRAPHIQL_VERSION`], every external
/// asset rewritten to [`PINNED_ASSETS`] with its integrity hash, and no
/// third-origin favicon.
fn graphiql_page() -> String {
    let page = GraphiQLSource::build()
        .endpoint("/graphql")
        .version(GRAPHIQL_VERSION)
        .finish();
    pin_page_assets(&page)
}

/// Post-process `GraphiQLSource::finish()`'s HTML (L-66, T78).
///
/// `GraphiQLSource` has no hook for `integrity` attributes, so each external
/// tag the template emits is found by its URL and its opening tag rewritten
/// whole: `<script src=… integrity=… crossorigin="anonymous">` or
/// `<link rel="stylesheet" href=… integrity=… crossorigin="anonymous" />`
/// (SRI on a cross-origin asset needs a CORS fetch; `unpkg.com` answers
/// `Access-Control-Allow-Origin: *`). The favicon tag is removed. A template
/// that changes shape — a URL moved, a tag added — is caught by
/// `test_graphiql_page_loads_only_pinned_assets_with_integrity`, which fails
/// if any external `src`/`href` in the result lacks an integrity hash; the
/// template is fixed by `Cargo.lock` (async-graphql 7.2.1) until then.
fn pin_page_assets(page: &str) -> String {
    let mut page = page.to_owned();
    for asset in &PINNED_ASSETS {
        let Some((start, end)) = enclosing_tag(&page, asset.template_url) else {
            continue;
        };
        let replacement = if page[start..].starts_with("<link") {
            format!(
                "<link rel=\"stylesheet\" href=\"{}\" integrity=\"{}\" crossorigin=\"anonymous\" />",
                asset.url, asset.integrity
            )
        } else {
            format!(
                "<script src=\"{}\" integrity=\"{}\" crossorigin=\"anonymous\">",
                asset.url, asset.integrity
            )
        };
        page.replace_range(start..end, &replacement);
    }
    if let Some((start, end)) = enclosing_tag(&page, TEMPLATE_FAVICON_URL) {
        page.replace_range(start..end, "");
    }
    page
}

/// The byte range of the opening tag whose attribute value is exactly `url`
/// (`"url"` quoted), from its `<` through its `>`.
fn enclosing_tag(page: &str, url: &str) -> Option<(usize, usize)> {
    let at = page.find(&format!("\"{url}\""))?;
    let start = page[..at].rfind('<')?;
    let end = at + page[at..].find('>')? + 1;
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 011 unit 18 (found in review): a request goes to the blocking pool
    /// only once there is a place for it — with every place taken it waits,
    /// holding no thread, and runs once one is given back — and keeps its
    /// place until its work has stopped, even when the request itself is
    /// dropped first (a timeout during work with no await).
    ///
    /// Bug-catch: WU-R148 (no cap on the requests on the pool), WU-R149 (the
    /// place given back with the request, its work still running).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn requests_on_the_blocking_pool_wait_for_a_place() {
        static PLACES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let taken = PLACES.acquire().await.expect("a place");
        let waiting = tokio::spawn(off_the_workers(&PLACES, async { 7 }));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!waiting.is_finished(), "it ran with no place free");
        drop(taken);
        assert_eq!(waiting.await.expect("it ran"), 7);

        let (release_sender, release) = std::sync::mpsc::channel::<()>();
        let running = tokio::spawn(off_the_workers(&PLACES, async move {
            // Work with no await, as a long read's.
            release.recv().ok();
        }));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while PLACES.available_permits() != 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "it never took its place"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        running.abort();
        let _ = running.await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            PLACES.available_permits(),
            0,
            "the request is gone, but its work still runs on its thread"
        );
        release_sender.send(()).expect("the work waits");
        while PLACES.available_permits() != 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "its place was never given back"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    /// L-66: both GraphiQL assets load the pinned release; no floating
    /// `graphiql@4/` reference survives.
    ///
    /// Bug-catch: drop `.version(GRAPHIQL_VERSION)` and the page loads
    /// `graphiql@4/graphiql.min.js`.
    #[test]
    fn test_graphiql_assets_are_pinned_to_an_exact_version() {
        let page = graphiql_page();
        let pinned = format!("https://unpkg.com/graphiql@{GRAPHIQL_VERSION}/");
        assert!(
            page.contains(&format!("{pinned}graphiql.min.js")),
            "script not pinned: {page}"
        );
        assert!(
            page.contains(&format!("{pinned}graphiql.min.css")),
            "stylesheet not pinned: {page}"
        );
        assert_eq!(
            page.matches("unpkg.com/graphiql@").count(),
            page.matches(pinned.as_str()).count(),
            "every graphiql asset carries the exact version"
        );
        assert_eq!(
            GRAPHIQL_VERSION.split('.').count(),
            3,
            "an exact major.minor.patch, not a range"
        );
    }

    /// Every `<script src>` and `<link href>` the page carries, as
    /// `(tag, url)`.
    fn external_references(page: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        let mut rest = page;
        while let Some(open) = rest.find('<') {
            let tail = &rest[open..];
            let Some(close) = tail.find('>') else { break };
            let tag = &tail[..=close];
            for attribute in ["src=\"", "href=\""] {
                if let Some(at) = tag.find(attribute) {
                    let value = &tag[at + attribute.len()..];
                    let value = &value[..value.find('"').unwrap()];
                    found.push((tag.to_owned(), value.to_owned()));
                }
            }
            rest = &tail[close + 1..];
        }
        found
    }

    /// L-66 (T78): the explorer page loads nothing that is not pinned. Every
    /// external `<script src>` / `<link href>` carries the `integrity` hash of
    /// its [`PINNED_ASSETS`] entry and `crossorigin="anonymous"`; React is the
    /// exact 18.3.1 production build; no development build, floating `@18`
    /// or `graphql.org` favicon remains. This is also the template-shape
    /// guard: if async-graphql's template moves or adds an asset, a reference
    /// without an integrity hash appears here and the test fails.
    ///
    /// Bug-catch: return `GraphiQLSource`'s page without `pin_page_assets`
    /// and the React development builds load with no integrity.
    #[test]
    fn test_graphiql_page_loads_only_pinned_assets_with_integrity() {
        let page = graphiql_page();
        let references = external_references(&page);
        assert_eq!(
            references.len(),
            PINNED_ASSETS.len(),
            "one reference per pinned asset: {references:?}"
        );
        for asset in &PINNED_ASSETS {
            let matching: Vec<_> = references
                .iter()
                .filter(|(_, url)| url == asset.url)
                .collect();
            assert_eq!(matching.len(), 1, "{} is loaded once: {page}", asset.url);
            let tag = &matching[0].0;
            assert!(
                tag.contains(&format!("integrity=\"{}\"", asset.integrity)),
                "{tag}"
            );
            assert!(tag.contains("crossorigin=\"anonymous\""), "{tag}");
        }
        for (tag, url) in &references {
            assert!(
                url.starts_with("https://"),
                "only pinned https assets: {tag}"
            );
            assert!(tag.contains("integrity=\"sha384-"), "no integrity: {tag}");
        }
        for unpinned in [
            "development",
            "react@18/",
            "react-dom@18/",
            "graphql.org",
            "graphiql@4/",
        ] {
            assert!(!page.contains(unpinned), "{unpinned} remains: {page}");
        }
        assert!(page.contains("react@18.3.1/umd/react.production.min.js"));
        assert!(page.contains("react-dom@18.3.1/umd/react-dom.production.min.js"));
    }

    /// The hashes are well-formed SHA-384 SRI values — `sha384-` and the
    /// base64 of 48 bytes — and every URL names an exact version.
    #[test]
    fn test_pinned_asset_hashes_are_sha384_and_urls_exact() {
        for asset in &PINNED_ASSETS {
            let encoded = asset
                .integrity
                .strip_prefix("sha384-")
                .unwrap_or_else(|| panic!("{}", asset.integrity));
            assert_eq!(encoded.len(), 64, "48 bytes of base64: {}", asset.integrity);
            assert!(encoded
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/'));
            let version = asset
                .url
                .split('@')
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap();
            assert_eq!(
                version.split('.').count(),
                3,
                "exact version: {}",
                asset.url
            );
        }
    }

    #[tokio::test]
    async fn test_schema_introspection() {
        let schema = build_schema();
        let result = schema
            .execute_as_operator("{ __schema { queryType { name } } }")
            .await;
        assert!(
            result.errors.is_empty(),
            "introspection errors: {:?}",
            result.errors
        );
        let data = result.data.into_json().unwrap();
        assert_eq!(data["__schema"]["queryType"]["name"], "QueryRoot");
    }

    #[tokio::test]
    async fn test_complexity_limits_heavy_resolver_aliasing() {
        // M-1 regression: aliasing an expensive resolver many times must be
        // rejected by the complexity budget (before execution) rather than
        // running thousands of full-ledger scans.
        let schema = build_schema();
        let mut query = String::from("{");
        for index in 0..64 {
            query.push_str(&format!(" a{index}: verify {{ ok }}"));
        }
        query.push('}');
        let result = schema.execute_as_operator(query).await;
        assert!(
            !result.errors.is_empty(),
            "64 aliased verify calls should exceed the complexity budget"
        );
        assert!(
            result
                .errors
                .iter()
                .any(|error| error.message.to_lowercase().contains("complex")),
            "expected a complexity error, got: {:?}",
            result.errors
        );
    }

    #[tokio::test]
    async fn test_complexity_limits_mutation_alias_batching() {
        // 0820-M1 completion (M-03): mutations rewrite + fsync the whole ledger
        // file, so alias batching must be budget-limited too.
        let schema = build_schema();
        let mut query = String::from("mutation {");
        for index in 0..16 {
            query.push_str(&format!(
                " a{index}: openAccount(name: \"Assets:X\", date: \"2024-01-01\")"
            ));
        }
        query.push('}');
        let result = schema.execute_as_operator(query).await;
        assert!(
            result
                .errors
                .iter()
                .any(|error| error.message.to_lowercase().contains("complex")),
            "16 aliased mutations should exceed the complexity budget, got: {:?}",
            result.errors
        );
    }

    #[tokio::test]
    async fn test_complexity_limits_account_at_aliasing() {
        // 0820-M1 completion (M-02): `account(at:)` replays the whole ledger, so
        // aliasing it must be budget-limited like the other heavy resolvers.
        let schema = build_schema();
        let mut query = String::from("{");
        for index in 0..16 {
            query.push_str(&format!(
                " a{index}: account(name: \"Assets:X\", at: \"2024-01-01\") {{ account }}"
            ));
        }
        query.push('}');
        let result = schema.execute_as_operator(query).await;
        assert!(
            result
                .errors
                .iter()
                .any(|error| error.message.to_lowercase().contains("complex")),
            "16 aliased account(at:) calls should exceed the complexity budget, got: {:?}",
            result.errors
        );
    }

    #[tokio::test]
    async fn test_complexity_allows_account_lookups_without_at() {
        // Current-balance lookups stay cheap: batching accounts WITHOUT `at`
        // must not trip the budget.
        let schema = build_schema();
        let mut query = String::from("{");
        for index in 0..16 {
            query.push_str(&format!(
                " a{index}: account(name: \"Assets:X\") {{ account }}"
            ));
        }
        query.push('}');
        let result = schema.execute_as_operator(query).await;
        assert!(
            !result
                .errors
                .iter()
                .any(|error| error.message.to_lowercase().contains("complex")),
            "account lookups without `at` should stay under the budget: {:?}",
            result.errors
        );
    }

    #[tokio::test]
    async fn test_complexity_allows_single_heavy_resolver() {
        // A single heavy resolver stays well within the budget.
        let schema = build_schema();
        let result = schema.execute_as_operator("{ verify { ok } }").await;
        assert!(
            result.errors.is_empty(),
            "single verify should be allowed: {:?}",
            result.errors
        );
    }

    #[tokio::test]
    async fn test_health_query() {
        let schema = build_schema();
        let result = schema
            .execute_as_operator("{ health { status heads peers version } }")
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        assert_eq!(data["health"]["status"], "ok");
        assert!(data["health"]["version"].is_string());
    }

    #[tokio::test]
    async fn test_all_query_fields_present() {
        let schema = build_schema();
        let result = schema
            .execute_as_operator(r#"{ __type(name: "QueryRoot") { fields { name } } }"#)
            .await;
        assert!(result.errors.is_empty());
        let data = result.data.into_json().unwrap();
        let field_names: Vec<&str> = data["__type"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        let expected = [
            "trialBalance",
            "balanceSheet",
            "incomeStatement",
            "incomeStatements",
            "balanceSheets",
            "cashFlowStatements",
            "groupedIncomeStatement",
            "journal",
            "transaction",
            "account",
            "verify",
            "health",
            "peers",
            "meshPeers",
        ];
        for name in &expected {
            assert!(field_names.contains(name), "missing query field: {name}");
        }
    }

    #[tokio::test]
    async fn test_all_mutation_fields_present() {
        let schema = build_schema();
        let result = schema
            .execute_as_operator(r#"{ __type(name: "MutationRoot") { fields { name } } }"#)
            .await;
        assert!(result.errors.is_empty());
        let data = result.data.into_json().unwrap();
        let field_names: Vec<&str> = data["__type"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        let expected = ["appendTransaction", "openAccount", "closeAccount"];
        for name in &expected {
            assert!(field_names.contains(name), "missing mutation field: {name}");
        }
    }

    #[tokio::test]
    async fn test_scalars_registered() {
        let schema = build_schema();
        for scalar_name in ["Date", "Decimal", "TxId"] {
            let query = format!(r#"{{ __type(name: "{scalar_name}") {{ name kind }} }}"#);
            let result = schema.execute_as_operator(&query).await;
            assert!(result.errors.is_empty());
            let data = result.data.into_json().unwrap();
            assert_eq!(
                data["__type"]["kind"], "SCALAR",
                "expected {scalar_name} to be a SCALAR"
            );
        }
    }

    /// The `Peer` type exposes membership only (0902 informational).
    ///
    /// `Peer.heads` was fed by a registry field that nothing ever wrote a head
    /// into, so it answered `[]` for every peer on every healthy mesh. Asserting
    /// the exact field set — rather than just that `heads` is gone — is what
    /// stops it being reintroduced as another always-empty list.
    #[tokio::test]
    async fn test_peer_type_exposes_membership_only() {
        let schema = build_schema();
        let result = schema
            .execute_as_operator(r#"{ __type(name: "Peer") { fields { name } } }"#)
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        let field_names: Vec<&str> = data["__type"]["fields"]
            .as_array()
            .expect("Peer must still be in the schema")
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        assert_eq!(field_names, vec!["id"]);

        // And querying the removed field is now a schema error, not an empty list.
        let removed = schema.execute_as_operator("{ peers { id heads } }").await;
        assert!(
            !removed.errors.is_empty(),
            "peers.heads must no longer resolve"
        );

        let live = schema.execute_as_operator("{ peers { id } }").await;
        assert!(live.errors.is_empty(), "errors: {:?}", live.errors);
    }

    #[tokio::test]
    async fn test_wired_schema_with_service() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();

        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger = Arc::new(RwLock::new(service));
        let broadcast = TransactionBroadcast::new();
        let schema = build_schema_with_service(
            ledger,
            broadcast,
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );

        // Health should show 0 heads.
        let result = schema
            .execute_as_operator("{ health { status heads } }")
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        assert_eq!(data["health"]["status"], "ok");
        assert_eq!(data["health"]["heads"], 0);
    }

    /// Boot a schema over a temp ledger holding exactly `bean` (M-08 tests).
    fn schema_over_ledger(bean: &str) -> (tempfile::TempDir, ApplicationSchema) {
        let (directory, _ledger, schema) = schema_and_ledger_over(bean);
        (directory, schema)
    }

    /// As [`schema_over_ledger`], but also hands back the `SharedLedger` so a
    /// test can drive the P2P receive path behind the schema's back (M-10).
    fn schema_and_ledger_over(bean: &str) -> (tempfile::TempDir, SharedLedger, ApplicationSchema) {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, bean).unwrap();
        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger: SharedLedger = Arc::new(RwLock::new(service));
        let schema = build_schema_with_service(
            Arc::clone(&ledger),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );
        (directory, ledger, schema)
    }

    /// A ledger whose single `balance` directive claims `asserted` for
    /// `Assets:Cash` on 2024-02-01, where the real balance is 1000.00 USD.
    fn ledger_asserting(asserted: &str) -> String {
        format!(
            "2024-01-01 open Assets:Cash USD\n\
             2024-01-01 open Equity:Opening USD\n\
             \n\
             2024-01-15 * \"Deposit\"\n  \
               openledger-author: \"test\"\n  \
               openledger-lamport: \"1\"\n  \
               openledger-parents: \"\"\n  \
               Assets:Cash                                      1000.00 USD\n  \
               Equity:Opening                                  -1000.00 USD\n\
             \n\
             2024-02-01 balance Assets:Cash {asserted} USD\n"
        )
    }

    const VERIFY_QUERY: &str = r"
        { verify {
            ok
            nodesChecked
            errors
            balanceAssertions {
                evaluated passed failed ok
                failures { account date expected actual currency }
            }
        } }
    ";

    /// T81 (M-51, M-52): `verify` names what the node holds back. A history
    /// record with an amount past the cap is held as text (an unparsable
    /// block, no id) and its child is quarantined with it; both are visible
    /// through the API, not only in the boot log.
    #[tokio::test]
    async fn test_verify_lists_the_quarantine() {
        let x_block = "2024-01-15 * \"X pre-upgrade\"\n  \
               openledger-author: \"test\"\n  \
               openledger-lamport: \"1\"\n  \
               openledger-parents: \"\"\n  \
               Assets:Cash                                      50000000000000000000000 USD\n  \
               Equity:Opening                                  -50000000000000000000000 USD\n";
        let entry_x =
            ledger::parse::parse_file_bounded(x_block, 0, ledger::parse::ParseLimits::IDENTIFY)
                .expect("parses with the cap lifted")
                .remove(0);
        let x_identifier = ledger::hash::compute_content_identifier(&entry_x);
        let child_block = format!(
            "2024-01-16 * \"Child\"\n  \
               openledger-author: \"test\"\n  \
               openledger-lamport: \"2\"\n  \
               openledger-parents: \"{x_identifier}\"\n  \
               Assets:Cash                                      5.00 USD\n  \
               Equity:Opening                                  -5.00 USD\n"
        );
        let child = ledger::parse::parse_file(&child_block).unwrap().remove(0);
        let child_identifier = ledger::hash::compute_content_identifier(&child);
        let text = format!(
            "2024-01-01 open Assets:Cash USD\n\n2024-01-01 open Equity:Opening\n\n{x_block}\n{child_block}"
        );
        let (_directory, schema) = schema_over_ledger(&text);
        let result = schema
            .execute_as_operator("{ verify { quarantined unparsableBlocks } }")
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        assert_eq!(data["verify"]["unparsableBlocks"], 1);
        assert_eq!(
            data["verify"]["quarantined"],
            serde_json::json!([child_identifier]),
            "the child of the refused record is quarantined and named"
        );
    }

    /// L-103 (T88, decision (30)): `verify` lists at most
    /// `MAXIMUM_LISTED_QUARANTINED` quarantined ids, like `errors`, and
    /// `quarantinedTotal` counts them all. 1,005 transactions naming a parent
    /// that exists nowhere are all held (H-23); the list stops at 1,000.
    ///
    /// Bug-catch: return every id again and the list is 1,005 long.
    #[tokio::test]
    async fn l103_verify_lists_at_most_a_thousand_quarantined_identifiers_and_counts_them_all() {
        let absent = "a".repeat(64);
        let mut text =
            "2024-01-01 open Assets:Cash USD\n\n2024-01-01 open Equity:Opening\n\n".to_owned();
        for index in 0..1_005u32 {
            text.push_str(&format!(
                "2024-01-16 * \"held {index}\"\n  \
                   openledger-author: \"test\"\n  \
                   openledger-lamport: \"{}\"\n  \
                   openledger-parents: \"{absent}\"\n  \
                   Assets:Cash                                      1.00 USD\n  \
                   Equity:Opening                                  -1.00 USD\n\n",
                index + 3
            ));
        }
        let (_directory, schema) = schema_over_ledger(&text);
        let result = schema
            .execute_as_operator("{ verify { quarantined quarantinedTotal } }")
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        assert_eq!(data["verify"]["quarantinedTotal"], 1_005);
        assert_eq!(
            data["verify"]["quarantined"].as_array().map(Vec::len),
            Some(crate::graphql::query::MAXIMUM_LISTED_QUARANTINED)
        );
    }

    #[tokio::test]
    async fn test_verify_surfaces_failing_balance_assertion() {
        // M-08 regression: `balance` directives reach the file through the
        // unvalidated catch-all — from a local edit or from an allowlisted peer
        // over gossip — and used to be stored and never evaluated, so a false
        // claim read as verified. `verify` must now report it, with the figures
        // that expose the lie.
        let (_directory, schema) = schema_over_ledger(&ledger_asserting("999.00"));

        let result = schema.execute_as_operator(VERIFY_QUERY).await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        let assertions = &data["verify"]["balanceAssertions"];

        assert_eq!(assertions["evaluated"], 1);
        assert_eq!(assertions["passed"], 0);
        assert_eq!(assertions["failed"], 1);
        assert_eq!(assertions["ok"], false);

        let failures = assertions["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 1, "expected one failure: {failures:?}");
        let failure = &failures[0];
        assert_eq!(failure["account"], "Assets:Cash");
        assert_eq!(failure["date"], "2024-02-01");
        assert_eq!(failure["currency"], "USD");
        assert_eq!(
            decimal(&failure["expected"]),
            rust_decimal_macros::dec!(999),
            "the claim in the file"
        );
        assert_eq!(
            decimal(&failure["actual"]),
            rust_decimal_macros::dec!(1000),
            "what the ledger actually holds"
        );

        // The structural verdict is untouched: a false claim is not DAG
        // corruption, so a peer cannot redden every node by gossiping one.
        assert_eq!(data["verify"]["ok"], true, "structural checks: {data:?}");
        assert_eq!(data["verify"]["errors"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn test_verify_reports_passing_balance_assertion() {
        let (_directory, schema) = schema_over_ledger(&ledger_asserting("1000.00"));

        let result = schema.execute_as_operator(VERIFY_QUERY).await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        let assertions = &data["verify"]["balanceAssertions"];

        assert_eq!(assertions["evaluated"], 1);
        assert_eq!(assertions["passed"], 1);
        assert_eq!(assertions["failed"], 0);
        assert_eq!(assertions["ok"], true);
        assert!(assertions["failures"].as_array().unwrap().is_empty());
        assert_eq!(data["verify"]["ok"], true);
    }

    #[tokio::test]
    async fn test_verify_reports_no_assertions_for_a_ledger_without_any() {
        // An empty summary means "nothing claimed", not "nothing checked".
        let (_directory, schema) = schema_over_ledger("2024-01-01 open Assets:Cash USD\n");

        let result = schema.execute_as_operator(VERIFY_QUERY).await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        let assertions = &data["verify"]["balanceAssertions"];
        assert_eq!(assertions["evaluated"], 0);
        assert_eq!(assertions["ok"], true);
        assert!(assertions["failures"].as_array().unwrap().is_empty());
    }

    /// Read a `Decimal` GraphQL scalar (a string on the wire, I4) from JSON.
    fn decimal(value: &serde_json::Value) -> rust_decimal::Decimal {
        value
            .as_str()
            .unwrap_or_else(|| panic!("Decimal must be a string on the wire: {value:?}"))
            .parse()
            .expect("valid decimal")
    }

    #[tokio::test]
    async fn test_introspection_disabled_when_graphiql_off() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();
        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let schema = build_schema_with_service(
            Arc::new(RwLock::new(service)),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            false,
            None,
        );
        let result = schema
            .execute_as_operator("{ __schema { queryType { name } } }")
            .await;
        let data = result.data.into_json().unwrap();
        assert!(
            data["__schema"].is_null(),
            "introspection should be disabled; data={data:?}"
        );
    }

    #[tokio::test]
    async fn test_append_transaction_rejects_invalid_flag() {
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();

        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let ledger = Arc::new(RwLock::new(service));
        let schema = build_schema_with_service(
            ledger,
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );

        let result = schema
            .execute_as_operator(
                r#"
                mutation {
                    appendTransaction(input: {
                        date: "2024-01-15"
                        flag: "nope"
                        postings: [
                            { account: "Assets:Cash", amount: { number: "1", currency: "USD" } }
                        ]
                    }) { txid }
                }
                "#,
            )
            .await;
        assert!(!result.errors.is_empty());
        assert!(
            result.errors[0].message.contains("flag"),
            "unexpected error: {:?}",
            result.errors
        );
    }

    #[tokio::test]
    async fn test_append_transaction_rejects_out_of_range_year() {
        // H-04 regression: chrono's `%Y` accepts `+10000-01-01` and re-emits the
        // sign, but the ledger's own file grammar requires four leading ASCII
        // digits. Persisting one such date would leave a `.bean` file that no
        // later boot can parse — one authorized mutation bricks the node. The
        // mutation must be refused and the file left untouched.
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();

        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let schema = build_schema_with_service(
            Arc::new(RwLock::new(service)),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );

        // Open the accounts first, so the append is refused for its date and
        // nothing else — otherwise the lifecycle check (I3) would mask the bug.
        for name in ["Assets:Cash", "Equity:Opening"] {
            let opened = schema
                .execute_as_operator(format!(
                    r#"mutation {{ openAccount(name: "{name}", date: "2024-01-01") }}"#
                ))
                .await;
            assert!(opened.errors.is_empty(), "errors: {:?}", opened.errors);
        }
        let before = std::fs::read_to_string(&bean_path).unwrap();

        let result = schema
            .execute_as_operator(
                r#"
                mutation {
                    appendTransaction(input: {
                        date: "+10000-01-01"
                        flag: "*"
                        postings: [
                            { account: "Assets:Cash", amount: { number: "1", currency: "USD" } },
                            { account: "Equity:Opening", amount: { number: "-1", currency: "USD" } }
                        ]
                    }) { txid }
                }
                "#,
            )
            .await;

        assert!(
            !result.errors.is_empty(),
            "a year outside 0001..=9999 must be rejected"
        );
        let message = result.errors[0].message.to_lowercase();
        assert!(
            message.contains("date") || message.contains("year"),
            "expected a date/year error, got: {:?}",
            result.errors
        );

        assert_eq!(
            std::fs::read_to_string(&bean_path).unwrap(),
            before,
            "the rejected date must never reach the ledger file"
        );
        LedgerService::boot(&bean_path, "test-node".to_owned())
            .expect("the ledger must still boot — the brick never happened");
    }

    #[tokio::test]
    async fn test_open_account_accepts_last_supported_date() {
        // The other side of H-04: the last date the file grammar can round-trip
        // stays usable, and the file it writes re-boots cleanly.
        let directory = tempfile::tempdir().unwrap();
        let bean_path = directory.path().join("test.bean");
        std::fs::write(&bean_path, "").unwrap();

        let service = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        let schema = build_schema_with_service(
            Arc::new(RwLock::new(service)),
            TransactionBroadcast::new(),
            p2p::node::PeerRegistry::new(),
            std::sync::Arc::new(security::signing::DisabledSignatureProvider),
            true,
            None,
        );

        let result = schema
            .execute_as_operator(
                r#"mutation { openAccount(name: "Assets:Cash", date: "9999-12-31") }"#,
            )
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);

        let on_disk = std::fs::read_to_string(&bean_path).unwrap();
        assert!(
            on_disk.starts_with("9999-12-31 open Assets:Cash"),
            "unexpected ledger file: {on_disk:?}"
        );
        let rebooted = LedgerService::boot(&bean_path, "test-node".to_owned()).unwrap();
        assert_eq!(rebooted.directive_count(), 1);
    }

    // ── 002-users-and-roles: roles on the live schema ───────────────────

    /// The production schema enforces the caller's role before anything runs:
    /// a **read** caller gets every query and is refused every mutation — the
    /// ledger unchanged — with `FORBIDDEN`; a **write** caller can post.
    ///
    /// Bug-catch: build the schema without `AccessControl`, or check the role
    /// after the resolver ran, and the read caller's account is opened.
    #[tokio::test]
    async fn a_read_caller_reads_and_is_refused_every_mutation() {
        use crate::access_control::{Caller, CallerIdentifier, Role};
        let (_directory, ledger, schema) = schema_and_ledger_over(
            "2024-01-01 open Assets:Cash USD\n2024-01-01 open Income:Salary USD\n",
        );
        let as_role = |role: Role, query: &str| {
            async_graphql::Request::new(query).data(Caller {
                who: CallerIdentifier::Operator,
                role,
            })
        };

        let read = schema
            .execute(as_role(Role::Read, "{ verify { ok } }"))
            .await;
        assert!(
            read.errors.is_empty(),
            "a read caller reads: {:?}",
            read.errors
        );

        let before = ledger.read().await.directive_count();
        for mutation in [
            r#"mutation { openAccount(name: "Assets:Bank", date: "2024-01-02") }"#,
            r#"mutation { closeAccount(name: "Assets:Cash", date: "2024-02-01") }"#,
            r#"mutation { appendTransaction(input: { date: "2024-01-03", narration: "x", postings: [
                { account: "Assets:Cash", amount: { number: "1", currency: "USD" } },
                { account: "Income:Salary" }] }) { txid } }"#,
        ] {
            let refused = schema.execute(as_role(Role::Read, mutation)).await;
            let error = refused
                .errors
                .first()
                .unwrap_or_else(|| panic!("refused: {mutation}"));
            assert_eq!(
                error
                    .extensions
                    .as_ref()
                    .and_then(|extensions| extensions.get("code"))
                    .map(ToString::to_string)
                    .as_deref(),
                Some("\"FORBIDDEN\""),
                "{mutation}: {error:?}"
            );
        }
        assert_eq!(
            ledger.read().await.directive_count(),
            before,
            "nothing was written"
        );

        let written = schema
            .execute(as_role(
                Role::Write,
                r#"mutation { openAccount(name: "Assets:Bank", date: "2024-01-02") }"#,
            ))
            .await;
        assert!(
            written.errors.is_empty(),
            "a write caller writes: {:?}",
            written.errors
        );
        assert_eq!(ledger.read().await.directive_count(), before + 1);
    }

    /// 006 (`docs/build-log/006-list-accounts`): `accounts` gives a **read**
    /// caller every account with an `open`, sorted by name — the ones no
    /// transaction has touched included — with its first `open` date, its
    /// `close` date while closed, and its currencies. One hand-typed `open`
    /// per account: boot refuses a second one of an open account (L-77), and
    /// the union over several is the ledger tests' case.
    ///
    /// Bug-catch: build the list from the read model's balances (what
    /// `trialBalance` lists) and `Expenses:Food` and `Liabilities:Card`,
    /// which hold no posting, are missing.
    #[tokio::test]
    async fn accounts_lists_every_opened_account_to_a_read_caller() {
        use crate::access_control::{Caller, CallerIdentifier, Role};
        let (_directory, _ledger, schema) = schema_and_ledger_over(
            "2024-01-01 open Assets:Cash USD\n\
             2024-01-01 open Income:Salary\n\
             2024-01-01 open Expenses:Food USD\n\
             2024-01-01 open Liabilities:Card USD\n\
             2024-06-30 close Liabilities:Card\n\
             2024-02-01 * \"Salary\"\n  Assets:Cash 100 USD\n  Income:Salary -100 USD\n",
        );
        let response = schema
            .execute(
                async_graphql::Request::new("{ accounts { name openedOn closedOn currencies } }")
                    .data(Caller {
                        who: CallerIdentifier::Operator,
                        role: Role::Read,
                    }),
            )
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data.into_json().unwrap(),
            serde_json::json!({ "accounts": [
                { "name": "Assets:Cash", "openedOn": "2024-01-01", "closedOn": null,
                  "currencies": ["USD"] },
                { "name": "Expenses:Food", "openedOn": "2024-01-01", "closedOn": null,
                  "currencies": ["USD"] },
                { "name": "Income:Salary", "openedOn": "2024-01-01", "closedOn": null,
                  "currencies": [] },
                { "name": "Liabilities:Card", "openedOn": "2024-01-01",
                  "closedOn": "2024-06-30", "currencies": ["USD"] },
            ]})
        );
    }

    /// A request that reaches the schema with no authenticated caller — only
    /// possible for a route that skipped the auth middleware — is refused, not
    /// run as anyone: the schema has no fallback.
    ///
    /// Bug-catch: fall back to the operator when no caller is attached and a
    /// route without the middleware runs as admin.
    #[tokio::test]
    async fn a_request_without_a_caller_is_refused() {
        let (_directory, _ledger, schema) =
            schema_and_ledger_over("2024-01-01 open Assets:Cash USD\n");
        let refused = schema.execute("{ verify { ok } }").await;
        let error = refused.errors.first().expect("refused");
        assert_eq!(
            error
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.get("code"))
                .map(ToString::to_string)
                .as_deref(),
            Some("\"FORBIDDEN\""),
            "{error:?}"
        );
        assert!(error.locations.is_empty(), "no made-up location: {error:?}");
    }

    // ── T33: `alreadyExisted` on appendTransaction (M-10, interim) ───────

    /// Accounts for the M-10 rent scenario — the recurring, predictable body a
    /// squatter can guess.
    const RENT_ACCOUNTS: &str = "2024-01-01 open Assets:Cash USD\n\
                                 2024-01-01 open Expenses:Rent USD\n";

    /// The victim's genuine monthly rent entry, as a GraphQL mutation.
    const RENT_MUTATION: &str = r#"
        mutation {
            appendTransaction(input: {
                date: "2024-02-01"
                flag: "*"
                payee: "Landlord"
                narration: "February rent"
                postings: [
                    { account: "Expenses:Rent", amount: { number: "1500.00", currency: "USD" } },
                    { account: "Assets:Cash", amount: { number: "-1500.00", currency: "USD" } }
                ]
            }) { txid author alreadyExisted }
        }
    "#;

    /// The same economic body, wearing another peer's envelope — what a
    /// squatter gossips onto the mesh before the victim writes it.
    fn rent_transaction_authored_by(author: &str) -> ledger::model::Directive {
        use ledger::model::{Amount, Flag, Posting, Transaction};
        use std::collections::BTreeMap;

        let posting = |account: &str, number: rust_decimal::Decimal| Posting {
            account: account.to_owned(),
            amount: Some(Amount {
                number,
                currency: "USD".to_owned(),
            }),
            cost: None,
            price: None,
            metadata: BTreeMap::new(),
        };
        let mut metadata = BTreeMap::new();
        metadata.insert("openledger-author".to_owned(), author.to_owned());
        metadata.insert("openledger-lamport".to_owned(), "3".to_owned());
        metadata.insert("openledger-parents".to_owned(), String::new());

        ledger::model::Directive::Transaction(Transaction {
            date: chrono::NaiveDate::from_ymd_opt(2024, 2, 1).unwrap(),
            flag: Flag::Complete,
            payee: Some("Landlord".to_owned()),
            narration: Some("February rent".to_owned()),
            tags: vec![],
            links: vec![],
            postings: vec![
                posting("Expenses:Rent", rust_decimal_macros::dec!(1500.00)),
                posting("Assets:Cash", rust_decimal_macros::dec!(-1500.00)),
            ],
            metadata,
        })
    }

    #[tokio::test]
    async fn test_append_transaction_reports_already_existed() {
        // M-10 (interim): appends are idempotent by economic content, so the
        // second call records nothing. It used to answer exactly like the
        // first — a txid and no errors — leaving the caller unable to tell that
        // its entry had been collapsed into an earlier identical one. The
        // payload must now carry that verdict on both calls.
        let (_directory, schema) = schema_over_ledger(RENT_ACCOUNTS);

        let first = schema.execute_as_operator(RENT_MUTATION).await;
        assert!(first.errors.is_empty(), "errors: {:?}", first.errors);
        let first = first.data.into_json().unwrap();
        assert_eq!(
            first["appendTransaction"]["alreadyExisted"], false,
            "the first append really inserts: {first:?}"
        );

        let second = schema.execute_as_operator(RENT_MUTATION).await;
        assert!(second.errors.is_empty(), "errors: {:?}", second.errors);
        let second = second.data.into_json().unwrap();
        assert_eq!(
            second["appendTransaction"]["alreadyExisted"], true,
            "an identical body records nothing new: {second:?}"
        );
        assert_eq!(
            second["appendTransaction"]["txid"], first["appendTransaction"]["txid"],
            "same economic body → same txid"
        );
    }

    #[tokio::test]
    async fn test_append_transaction_reports_a_body_a_peer_squatted_first() {
        // M-10 proper: the content hash excludes every `openledger-*` key, so a
        // peer that can predict a recurring body (rent, salary) publishes it
        // under ITS OWN author/signature first. The victim's genuine append
        // then resolves as a duplicate and the mesh keeps crediting the
        // squatter — and the caller used to see nothing but success.
        let (_directory, ledger, schema) = schema_and_ledger_over(RENT_ACCOUNTS);

        // The squatter's copy arrives over the P2P receive path.
        ledger
            .write()
            .await
            .insert_remote_directive(rent_transaction_authored_by("peer-squatter"))
            .unwrap()
            .expect("the squatter's entry is new to this node");

        let result = schema.execute_as_operator(RENT_MUTATION).await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        assert_eq!(
            data["appendTransaction"]["alreadyExisted"], true,
            "the squatter got there first: {data:?}"
        );
        // The warning is warranted: the envelope on record is not the caller's.
        assert_eq!(
            data["appendTransaction"]["author"], "peer-squatter",
            "the mesh still attributes the event to the squatter: {data:?}"
        );
    }

    #[tokio::test]
    async fn test_append_transaction_payload_keeps_its_existing_fields() {
        // The M-10 signal is additive: `alreadyExisted` joins the payload, and
        // every field clients already select off `appendTransaction` still
        // resolves in the same shape.
        let (_directory, schema) = schema_over_ledger(RENT_ACCOUNTS);

        let result = schema
            .execute_as_operator(
                r#"
                mutation {
                    appendTransaction(input: {
                        date: "2024-02-01"
                        flag: "*"
                        payee: "Landlord"
                        narration: "February rent"
                        postings: [
                            { account: "Expenses:Rent", amount: { number: "1500.00", currency: "USD" } },
                            { account: "Assets:Cash", amount: { number: "-1500.00", currency: "USD" } }
                        ]
                    }) {
                        txid date flag payee narration tags links author signature parents
                        postings {
                            account
                            amount { number currency }
                            cost { number currency }
                            price { number currency }
                        }
                    }
                }
                "#,
            )
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let transaction = &result.data.into_json().unwrap()["appendTransaction"];
        assert_eq!(transaction["txid"].as_str().unwrap().len(), 64);
        assert_eq!(transaction["date"], "2024-02-01");
        assert_eq!(transaction["flag"], "*");
        assert_eq!(transaction["payee"], "Landlord");
        assert_eq!(transaction["author"], "test-node");
        assert_eq!(transaction["postings"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn test_append_transaction_payload_declares_already_existed() {
        // Schema-level: the field is non-null Boolean, so a client can rely on
        // it being present on every successful append.
        let schema = build_schema();
        let result = schema
            .execute_as_operator(
                r#"{ __type(name: "AppendedTransaction") {
                        fields { name type { kind ofType { name } } }
                   } }"#,
            )
            .await;
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let data = result.data.into_json().unwrap();
        let fields = data["__type"]["fields"].as_array().unwrap();

        let already_existed = fields
            .iter()
            .find(|field| field["name"] == "alreadyExisted")
            .unwrap_or_else(|| panic!("appendTransaction payload must expose it: {fields:?}"));
        assert_eq!(already_existed["type"]["kind"], "NON_NULL");
        assert_eq!(already_existed["type"]["ofType"]["name"], "Boolean");

        // …alongside — not instead of — the transaction fields it flattens in.
        let names: Vec<&str> = fields
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        for name in ["txid", "date", "flag", "postings", "author", "parents"] {
            assert!(names.contains(&name), "payload lost {name}: {names:?}");
        }
    }
}
