//! Adding, removing and restarting ledgers while the node runs
//! (`docs/build-log/003-multi-ledger-node`, step 4): the node endpoint,
//! `/node/graphql`, for the operator key only.
//!
//! - `ledgers` lists every ledger the node holds: served, or refused and why,
//!   with its node id and fixed UDP port.
//! - `addLedger(name, settings)` — or `addLedger(name, newMeshPorts)`, the
//!   settings composed here for a mesh of its own ([`new_mesh_settings`]) —
//!   writes the ledger's folder in `ledgersDir` —
//!   its `ledger.json` and, when it signs or replicates, its node key — under
//!   a temporary name, renames it into place, and starts it. A restart in
//!   between sees all of it or none of it.
//! - `removeLedger(name)` stops the ledger — no new request reaches it, the
//!   ones it was serving finish, its journal is folded in — and moves its
//!   folder to `ledgersDir/.removed/<name>-<UTC time>`. Nothing is deleted.
//! - `restartLedger(name)` stops a folder ledger and starts it again from its
//!   `ledger.json`, so an edited file is picked up without stopping the node.
//! - `setPeerDetails(name, nodeId, …)` names a company's peer for `meshPeers`
//!   (011 unit 15), in its `ledger.json`, without stopping it.
//! - `startLedgerOver(name, keep, confirmName)` archives a company's books and
//!   starts it on empty ones in a new mesh, its people, label and fiscal year
//!   start kept (015, [`crate::start_over`]); `ledgerArchives(name)` lists
//!   its archives.
//!
//! One change at a time, each on a task of its own: a request cut short (a
//! timeout, a closed connection) never leaves a ledger half added or half
//! stopped. The config file's own ledger (`default`) changes only with the
//! node.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_graphql::{
    Context, EmptySubscription, Enum, ErrorExtensions, Object, Schema, SimpleObject,
};
use async_graphql_axum::{GraphQLRequest, GraphQLResponse};
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tracing::{error, info, warn, Instrument};

use crate::config::{
    is_valid_ledger_name, ledgers_in_conflict, LedgerConfiguration, DEFAULT_LEDGER, LEDGER_FILE,
};
use crate::ledger_runtime::{self, NodeSettings, RunningLedger};
use crate::ledgers::{LedgerState, Ledgers, Taken};
use crate::mesh_invite::{self, MeshLine, INVITE_PREFIX, REPLY_PREFIX};
use crate::request_log::{RequestNote, RootFields};

/// The longest `ledger.json` `addLedger` writes: settings are a few hundred
/// bytes; a long allowlist fits many times over.
const MAXIMUM_SETTINGS_BYTES: usize = 64 * 1024;

/// The node schema's complexity budget, and a change's cost within it: one
/// change per request, so one request never adds a hundred ledgers.
const NODE_MAXIMUM_COMPLEXITY: usize = 1000;
const CHANGE_COMPLEXITY: usize = 600;

/// The node endpoint's schema.
pub(crate) type NodeSchema = Schema<NodeQuery, NodeMutation, EmptySubscription>;

/// What the node endpoint works on: the node's ledgers and where their
/// folders are.
pub(crate) struct NodeAdmin {
    ledgers: Ledgers,
    ledgers_directory: PathBuf,
    node: NodeSettings,
    maximum_ledgers: usize,
    /// Held for each change, and by the node's shutdown: one at a time.
    busy: tokio::sync::Mutex<()>,
}

/// A change refused, with its code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub code: &'static str,
    pub message: String,
    /// For `BANKS_CONNECTED` (024): what the refusal can say of the
    /// company's bank connections, in its extensions.
    pub banks: Option<BanksHeld>,
}

/// What a `BANKS_CONNECTED` refusal says of the company's bank connections
/// (024), so a reader needn't take it from the message's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BanksHeld {
    /// `extensions.banks`: each bank by name, or by its item id when it has
    /// none, as `removedBanks` names them.
    Named(Vec<String>),
    /// `extensions.plaidOff: true`: no Plaid service runs for the company on
    /// this server (Plaid off for it, or the company not served), so the
    /// names can't be read and the same call can't get past the refusal.
    PlaidOff,
}

pub(crate) fn refused(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        code,
        message: message.into(),
        banks: None,
    }
}

/// A `BANKS_CONNECTED` refusal saying what it can of the banks (024).
fn refused_for_banks(message: impl Into<String>, banks: Option<BanksHeld>) -> Refusal {
    Refusal {
        banks,
        ..refused("BANKS_CONNECTED", message)
    }
}

impl Refusal {
    fn into_error(self) -> async_graphql::Error {
        let Refusal {
            code,
            message,
            banks,
        } = self;
        async_graphql::Error::new(message).extend_with(|_, extension| {
            extension.set("code", code);
            match &banks {
                Some(BanksHeld::Named(names)) => extension.set("banks", names.clone()),
                Some(BanksHeld::PlaidOff) => extension.set("plaidOff", true),
                None => {}
            }
        })
    }
}

/// One ledger, as the node endpoint shows it.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
#[graphql(name = "LedgerInfo")]
pub(crate) struct LedgerInformation {
    pub name: String,
    pub served: bool,
    /// Why it is not served.
    pub reason: Option<String>,
    /// Its node id, for the other nodes' `p2p.bootstrapEndpointIds`; none
    /// when it neither signs nor replicates.
    #[graphql(name = "nodeId")]
    pub node_identifier: Option<String>,
    /// The UDP port its P2P endpoint listens on, when fixed.
    pub listen_port: Option<u16>,
    /// The company's display label; none until one is set, or when not
    /// served.
    pub label: Option<String>,
}

impl From<LedgerState> for LedgerInformation {
    fn from(state: LedgerState) -> Self {
        LedgerInformation {
            name: state.name,
            served: state.reason.is_none(),
            reason: state.reason,
            node_identifier: state.node_identifier,
            listen_port: state.listen_port,
            label: state.label,
        }
    }
}

/// A ledger removed: where its folder went.
#[derive(SimpleObject, Debug, Clone)]
pub(crate) struct RemovedLedger {
    pub name: String,
    /// The folder's new place; none when it had no folder left to move.
    pub moved_to: Option<String>,
}

/// A company joined from an invitation, and the reply for the inviting
/// server's operator to accept (step 5).
#[derive(SimpleObject, Debug, Clone)]
pub(crate) struct JoinedLedger {
    pub ledger: LedgerInformation,
    pub reply: String,
    /// The node ids this server now trusts for the company: every server the
    /// invitation named, the inviter first. Each must accept the reply.
    pub trusts: Vec<String>,
}

/// A reply accepted: the node now trusted, and where (step 5).
#[derive(SimpleObject, Debug, Clone)]
pub(crate) struct AcceptedLedger {
    pub ledger: LedgerInformation,
    #[graphql(name = "nodeId")]
    pub node_identifier: String,
    pub address: String,
}

/// What a company keeps when its books start over (015).
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartOverKeep {
    /// No accounts and no entries: the company keeps its people, its label,
    /// its fiscal year start and the app's settings records (dimensions).
    CleanSlate,
    /// No entries; the accounts open now kept as they are — each opened on
    /// its earliest date, with its currencies and metadata — and all a clean
    /// slate keeps. Closed accounts stay in the archive.
    KeepAccounts,
    /// What `KEEP_ACCOUNTS` keeps, and the bank connections too (unit 4):
    /// each one's transactions fetched again from the start, into an empty
    /// bank inbox, at once.
    FetchAgain,
    /// What `KEEP_ACCOUNTS` keeps but the accounts a bank connection is
    /// mapped to (unit 4); the connections removed.
    DropBankAccounts,
}

impl StartOverKeep {
    /// Its name in an archive's id and `archive.json`.
    fn as_archive_kind(self) -> &'static str {
        match self {
            StartOverKeep::CleanSlate => "clean-slate",
            StartOverKeep::KeepAccounts => "keep-accounts",
            StartOverKeep::FetchAgain => "fetch-again",
            StartOverKeep::DropBankAccounts => "drop-bank-accounts",
        }
    }

    /// Whether the accounts open now are kept (some of them, for
    /// `DROP_BANK_ACCOUNTS`).
    fn keeps_accounts(self) -> bool {
        !matches!(self, StartOverKeep::CleanSlate)
    }

    /// Whether the bank connections are kept.
    fn keeps_banks(self) -> bool {
        matches!(self, StartOverKeep::FetchAgain)
    }
}

/// How a company's books are replaced: started over, leaving out the
/// accounts named (`DROP_BANK_ACCOUNTS`), or an archive put back.
#[derive(Clone, Copy)]
enum Replacement<'a> {
    StartOver(StartOverKeep, &'a BTreeSet<String>),
    Restore(&'a str),
}

/// One of a company's archived books (015).
#[derive(SimpleObject, Debug, Clone)]
pub(crate) struct LedgerArchive {
    /// Its folder's name in the company's `archives/`: when, and how.
    #[graphql(name = "id")]
    pub identifier: String,
    /// How the books were archived: by a start-over, its option
    /// (`clean-slate`, `keep-accounts`, `fetch-again` or
    /// `drop-bank-accounts`), or `restore` for the books a restore replaced.
    pub kind: String,
    /// When, in UTC (RFC 3339).
    pub at: String,
    /// This server's node id in those books' mesh.
    #[graphql(name = "nodeId")]
    pub node_identifier: Option<String>,
    /// Those books' mesh.
    #[graphql(name = "meshId")]
    pub mesh_identifier: Option<String>,
    /// Who archived them: `operator`. None for an archive from before 015
    /// unit 2.
    pub by: Option<String>,
    /// The entries the books held, an edited entry once. None while they
    /// can't be read.
    pub entries: Option<u32>,
    /// The accounts open in them.
    pub accounts: Option<u32>,
    /// The people with access to them.
    pub people: Option<u32>,
    /// This server's bank connections when they were archived (0 before 015
    /// unit 4).
    pub banks: Option<u32>,
    /// The bytes the archive's files take on this server's disk.
    pub bytes: f64,
}

impl LedgerArchive {
    fn of(
        identifier: String,
        information: crate::start_over::ArchiveInformation,
        bytes: u64,
    ) -> Self {
        let counts = information.counts;
        LedgerArchive {
            identifier,
            kind: information.kind,
            at: information.at,
            node_identifier: information.node_identifier,
            mesh_identifier: information.mesh_identifier,
            by: information.by,
            entries: counts.map(|counts| counts.entries),
            accounts: counts.map(|counts| counts.accounts),
            people: counts.map(|counts| counts.people),
            banks: counts.map(|counts| counts.banks),
            #[allow(clippy::cast_precision_loss)]
            bytes: bytes as f64,
        }
    }
}

/// How `ledgerArchiveFile` gives an archive's books (015 unit 2).
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveFileForm {
    /// The `.bean` as archived: every record with its signature, as a
    /// restore puts it back.
    AsStored,
    /// A clean Beancount file, as a company's `/ledger.bean` gives its live
    /// books: one `open` per account with its metadata, no signatures and
    /// no access records.
    Clean,
}

/// A company's served books, about to be replaced.
struct Replaced {
    books: crate::graphql::SharedLedger,
    configuration: LedgerConfiguration,
    node_identifier: Option<String>,
}

/// An archive put back (015 unit 2).
#[derive(SimpleObject, Debug, Clone)]
pub(crate) struct RestoredArchive {
    /// The company, served on the books put back, with their node id.
    pub ledger: LedgerInformation,
    /// The archive put back, as it was listed; it is no longer an archive.
    pub restored: LedgerArchive,
    /// Where the books it replaced went.
    pub archive: LedgerArchive,
    /// How many people the company has on the books put back.
    pub people: usize,
}

/// A company started over (015): its books archived, and what it is now.
#[derive(SimpleObject, Debug, Clone)]
pub(crate) struct StartedOver {
    /// The company, served on its new books, with its new node id.
    pub ledger: LedgerInformation,
    /// Where its books went.
    pub archive: LedgerArchive,
    /// How many people it kept, each with their key.
    pub people: usize,
    /// How many accounts it kept (0 for `CLEAN_SLATE`).
    pub accounts: usize,
    /// The bank connections removed from this server, by the bank's name
    /// (its item id when it has none): at Plaid, for good.
    #[graphql(name = "removedBanks")]
    pub removed_banks: Vec<String>,
}

/// What [`NodeAdmin::replace_books`] did: the company served again, the
/// archive made, and how many people and accounts it kept.
struct Replacing {
    ledger: LedgerInformation,
    archive: LedgerArchive,
    people: usize,
    accounts: usize,
}

/// What this server now calls a company's peer (011 unit 15).
#[derive(SimpleObject, Debug, Clone)]
#[graphql(name = "PeerDetails")]
pub(crate) struct PeerDetailsSet {
    #[graphql(name = "nodeId")]
    pub node_identifier: String,
    pub name: Option<String>,
    pub web_address: Option<String>,
}

impl NodeAdmin {
    pub(crate) fn new(
        ledgers: Ledgers,
        ledgers_directory: PathBuf,
        node: NodeSettings,
        maximum_ledgers: usize,
    ) -> Self {
        NodeAdmin {
            ledgers,
            ledgers_directory,
            node,
            maximum_ledgers,
            busy: tokio::sync::Mutex::new(()),
        }
    }

    /// Stop every ledger, after any change under way has finished (a ledger
    /// being added is stopped with the rest, not left running). No change runs
    /// after: `busy` stays held (review), so one queued behind the shutdown
    /// never starts a ledger nothing will stop.
    pub(crate) async fn stop_all(&self) {
        let busy = self.busy.lock().await;
        self.ledgers.stop_all().await;
        std::mem::forget(busy);
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.ledgers_directory.join(name)
    }

    /// `name` as a folder ledger's: a valid name, not the config file's.
    fn folder_name(name: &str) -> Result<(), Refusal> {
        if name == DEFAULT_LEDGER {
            return Err(refused(
                "INVALID_INPUT",
                "\"default\" is the config file's own ledger: it changes with the config file and a restart of the node",
            ));
        }
        if !is_valid_ledger_name(name) {
            return Err(refused(
                "INVALID_INPUT",
                format!(
                    "{name:?} is not a ledger name: 1 to 40 of a-z, 0-9 and -, not starting with -"
                ),
            ));
        }
        Ok(())
    }

    /// The ledgers in conflict with `config` as `name`, beside every other
    /// ledger served — the rules boot applies (`ledgers_in_conflict`).
    async fn conflict(&self, name: &str, configuration: &LedgerConfiguration) -> Option<String> {
        let others = self.ledgers.served_configurations(name).await;
        let mut all: Vec<(&str, &LedgerConfiguration)> = others
            .iter()
            .map(|(name, configuration)| (name.as_str(), configuration))
            .collect();
        all.push((name, configuration));
        if let Some(reason) = ledgers_in_conflict(&all, self.maximum_ledgers)
            .into_iter()
            .find(|(refused, _)| refused == name)
            .map(|(_, reason)| reason)
        {
            return Some(reason);
        }
        // 007 step 6e: a ledger that is down still has its Plaid environment,
        // as it has its port (`taken_ports`): a ledger in the other one would
        // be accepted now and refused — the whole company not served — at the
        // next boot.
        if configuration.plaid.enabled {
            let served: std::collections::HashSet<&str> =
                others.iter().map(|(other, _)| other.as_str()).collect();
            for (other, environment) in self.plaid_environments_on_disk() {
                if other != name
                    && !served.contains(other.as_str())
                    && environment != configuration.plaid.environment
                {
                    return Some(format!(
                        "ledger \"{other}\" (not served now) uses Plaid's {} environment; the node holds one Plaid secret, so its Plaid ledgers share one plaid.environment",
                        environment.name()
                    ));
                }
            }
        }
        None
    }

    /// The Plaid environment of every folder in `ledgersDir` whose
    /// `ledger.json` turns Plaid on, served or not (a file that does not read
    /// is skipped: that ledger cannot start).
    fn plaid_environments_on_disk(&self) -> Vec<(String, crate::config::PlaidEnvironment)> {
        let Ok(folders) = crate::config::ledger_folders(&self.ledgers_directory) else {
            return Vec::new();
        };
        folders
            .into_iter()
            .filter_map(|(name, path)| {
                let text = std::fs::read_to_string(path.ok()?.join(LEDGER_FILE)).ok()?;
                let value: serde_json::Value = serde_json::from_str(&text).ok()?;
                let plaid = value.get("plaid")?;
                if plaid.get("enabled")?.as_bool()? {
                    let environment =
                        match plaid.get("environment").and_then(|value| value.as_str()) {
                            None | Some("sandbox") => crate::config::PlaidEnvironment::Sandbox,
                            Some("production") => crate::config::PlaidEnvironment::Production,
                            Some(_) => return None,
                        };
                    Some((name, environment))
                } else {
                    None
                }
            })
            .collect()
    }

    /// The UDP ports the node's ledgers have, served or not (review, step 4):
    /// every served ledger's — the config file's included — and every
    /// folder's in `ledgersDir`, whether it loads, was refused at boot or was
    /// copied in and never started. A ledger that is down holds no port, but
    /// it has one: giving it to a new company makes the two conflict at the
    /// next boot, and one or neither is served.
    pub(crate) async fn taken_ports(&self) -> std::collections::HashSet<u16> {
        let mut taken: std::collections::HashSet<u16> = self
            .ledgers
            .served_configurations("")
            .await
            .iter()
            .filter_map(|(_, configuration)| crate::ledgers::fixed_listen_port(configuration))
            .collect();
        if let Ok(folders) = crate::config::ledger_folders(&self.ledgers_directory) {
            for path in folders.into_iter().filter_map(|(_, path)| path.ok()) {
                let port = std::fs::read_to_string(path.join(LEDGER_FILE))
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .and_then(|value| value.pointer("/p2p/listenPort")?.as_u64())
                    .and_then(|port| u16::try_from(port).ok())
                    .filter(|port| *port != 0);
                taken.extend(port);
            }
        }
        taken
    }

    /// Add ledger `name` with `settings` (a `ledger.json`; `{}` when none) —
    /// or, with `new_mesh`, in a mesh of its own on a free UDP port in that
    /// range ([`new_mesh_settings`]; 005 step 4). With `label`, the company's
    /// first label record (011 unit 2), written once it is served — checked
    /// before anything is made, so a label refused adds no company.
    pub(crate) async fn add(
        &self,
        name: &str,
        settings: Option<&str>,
        new_mesh: Option<&str>,
        label: Option<&str>,
    ) -> Result<LedgerInformation, Refusal> {
        let label = label
            .map(crate::company_label::checked)
            .transpose()
            .map_err(|message| refused("INVALID_INPUT", message))?;
        self.add_joined(name, settings, new_mesh, None, label.as_deref())
            .await
    }

    /// Write `label` as served ledger `name`'s label, through its own schema
    /// as the operator (`setLabel`: signed, committed and gossiped as every
    /// write is), and return it — or none, with a warning, when it could not
    /// be written: the company is added either way, and `setLabel` can set it.
    async fn set_label(&self, name: &str, label: &str) -> Option<String> {
        let Some(schema) = self.ledgers.schema_of(name).await else {
            warn!(ledger = %name, "the label was not set: the ledger is not served");
            return None;
        };
        let response = schema
            .execute(
                async_graphql::Request::new(
                    "mutation($label: String!) { setLabel(label: $label) }",
                )
                .variables(async_graphql::Variables::from_json(
                    serde_json::json!({ "label": label }),
                ))
                .data(crate::access_control::Caller::operator()),
            )
            .await;
        match response.errors.first() {
            None => Some(label.to_owned()),
            Some(error) => {
                warn!(ledger = %name, error = %error.message, "the label was not set");
                None
            }
        }
    }

    /// [`Self::add`], or — with `join`, an invitation, and `new_mesh` the
    /// ports — the company it invites to, its mesh joined on a free port of
    /// that range ([`mesh_invite::joined_settings`]; step 5).
    async fn add_joined(
        &self,
        name: &str,
        settings: Option<&str>,
        new_mesh: Option<&str>,
        join: Option<&MeshLine>,
        label: Option<&str>,
    ) -> Result<LedgerInformation, Refusal> {
        let _busy = self.busy.lock().await;
        Self::folder_name(name)?;
        let folder = self.folder(name);
        if self.ledgers.holds(name).await || folder.symlink_metadata().is_ok() {
            return Err(refused(
                "LEDGER_EXISTS",
                format!(
                    "ledger \"{name}\" already has a folder in ledgersDir ({}); remove it first, or restart it to pick up its ledger.json",
                    folder.display()
                ),
            ));
        }
        let composed;
        let settings = match (settings, new_mesh, join) {
            (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
                return Err(refused(
                    "INVALID_INPUT",
                    "give settings or a new mesh's ports, not both",
                ))
            }
            (None, None, Some(_)) => {
                return Err(refused(
                    "INVALID_INPUT",
                    "a join needs the ports it may take",
                ))
            }
            (None, Some(ports), join) => {
                let range = PortRange::parse(ports)?;
                let taken = self.taken_ports().await;
                composed = match join {
                    Some(invitation) => mesh_invite::joined_settings(
                        invitation,
                        free_port(range, &taken, datagram_port_is_free)?,
                    ),
                    None => new_mesh_settings(range, &taken, datagram_port_is_free)?,
                };
                Some(composed.as_str())
            }
            (settings, None, None) => settings,
        };
        let settings = settings.unwrap_or("{}\n");
        if settings.len() > MAXIMUM_SETTINGS_BYTES {
            return Err(refused(
                "INVALID_INPUT",
                format!("the settings are longer than {MAXIMUM_SETTINGS_BYTES} bytes"),
            ));
        }
        if !serde_json::from_str::<serde_json::Value>(settings).is_ok_and(|value| value.is_object())
        {
            return Err(refused(
                "INVALID_INPUT",
                "the settings are not a JSON object (a ledger.json)",
            ));
        }

        // Written aside, under a name boot skips, and renamed into place.
        let staging = {
            let (directory, name, settings) = (
                self.ledgers_directory.clone(),
                name.to_owned(),
                settings.to_owned(),
            );
            tokio::task::spawn_blocking(move || write_staging(&directory, &name, &settings))
                .await
                .map_err(|error| refused("START_FAILED", error.to_string()))?
                .map_err(|error| {
                    refused(
                        "START_FAILED",
                        format!("could not write the ledger's folder: {error}"),
                    )
                })?
        };
        let discard = |reason: Refusal| {
            if let Err(error) = std::fs::remove_dir_all(&staging) {
                error!(%error, path = %staging.display(), "could not remove a ledger folder that was never served");
            }
            reason
        };
        let configuration = match LedgerConfiguration::load_folder(&staging) {
            Ok(configuration) => configuration,
            Err(error) => {
                let message = error.to_string().replace(
                    &staging.display().to_string(),
                    &folder.display().to_string(),
                );
                return Err(discard(refused("INVALID_INPUT", message)));
            }
        };
        if let Some(reason) = self.conflict(name, &configuration).await {
            return Err(discard(refused("LEDGER_CONFLICT", reason)));
        }
        // Its node key, made now so that a ledger that signs without
        // replicating has one too: a new ledger is a new identity.
        if configuration.peer_to_peer.enabled || configuration.signing.enabled {
            let key = Path::new(&configuration.peer_to_peer.secret_key_path);
            if let Err(error) = crate::p2p_service::load_or_create_secret_key(key) {
                return Err(discard(refused(
                    "START_FAILED",
                    format!("could not create the ledger's node key: {error}"),
                )));
            }
        }
        if let Err(error) = place(&staging, &folder) {
            return Err(discard(refused(
                "START_FAILED",
                format!("could not move the ledger's folder into place: {error}"),
            )));
        }
        info!(ledger = %name, folder = %folder.display(), "ledger added");

        let configuration = match LedgerConfiguration::load_folder(&folder) {
            Ok(configuration) => configuration,
            Err(error) => return Err(self.set_aside_failed(name, error.to_string())),
        };
        match ledger_runtime::start(name, &configuration, &self.node).await {
            // The label is written before `busy` is let go, so no restart or
            // removal of the new ledger comes between (review).
            Ok(running) => {
                let mut served = self.serve(name, running).await?;
                if let Some(label) = label {
                    served.label = self.set_label(name, label).await;
                }
                Ok(served)
            }
            Err(ledger_runtime::StartFailed) => Err(self.set_aside_failed(
                name,
                "it could not start; the node's log says why".to_owned(),
            )),
        }
    }

    /// A ledger added that did not start: its folder moved aside, so the
    /// next boot does not try it again, and the refusal.
    fn set_aside_failed(&self, name: &str, reason: String) -> Refusal {
        match move_aside(&self.ledgers_directory, name, "-failed") {
            Ok(moved) => refused(
                "START_FAILED",
                format!(
                    "ledger \"{name}\" was not served: {reason}. Its folder was moved to {}",
                    moved.display()
                ),
            ),
            Err(error) => refused(
                "START_FAILED",
                format!(
                    "ledger \"{name}\" was not served: {reason}. Its folder could not be moved aside ({error}), so the next boot will try it again"
                ),
            ),
        }
    }

    /// Serve `running`, started as `name`, and say so.
    async fn serve(
        &self,
        name: &str,
        running: RunningLedger,
    ) -> Result<LedgerInformation, Refusal> {
        let node_identifier = running.node_identifier.clone();
        let listen_port = crate::ledgers::fixed_listen_port(&running.configuration);
        let label =
            crate::company_label::current(running.health.ledger.read().await.dag().label_records());
        if let Err(running) = self
            .ledgers
            .insert_running(name, running, self.node.graphiql)
            .await
        {
            stop(name, *running).await;
            return Err(refused(
                "LEDGER_EXISTS",
                format!("ledger \"{name}\" is already served"),
            ));
        }
        info!(ledger = %name, "ledger served");
        Ok(LedgerInformation {
            name: name.to_owned(),
            served: true,
            reason: None,
            node_identifier,
            listen_port,
            label,
        })
    }

    /// Refused while ledger `name` holds bank connections, judged from its
    /// store's names (no key needed) once its connects and disconnects under
    /// way have finished and no new one can start: `BANKS_CONNECTED`, naming
    /// them in `extensions.banks` or saying `extensions.plaidOff` (024), or
    /// `BANKS_UNKNOWN` when the store cannot be read. A refusal reopens them,
    /// and the ledger serves on as before; otherwise they stay closed for the
    /// stop that follows. `what` is the change, for the message.
    async fn refuse_with_banks(
        &self,
        name: &str,
        folder: &Path,
        what: &str,
    ) -> Result<(), Refusal> {
        let plaid = self.ledgers.plaid_of(name).await;
        if let Some(plaid) = &plaid {
            plaid.close().await;
        }
        let banks = if folder.symlink_metadata().is_ok() {
            match crate::plaid::connected_item_count(folder) {
                Ok(0) => None,
                Ok(count) => Some(refused_for_banks(
                    format!(
                        "ledger \"{name}\" has {count} bank connection(s) through Plaid: \
                         disconnect them first (disconnectBank), so none is left live at \
                         Plaid; nothing was {what}"
                    ),
                    banks_held_by(plaid.as_deref()).await,
                )),
                Err(error) => Some(refused(
                    "BANKS_UNKNOWN",
                    format!(
                        "ledger \"{name}\": its secret store cannot be read ({error}), so \
                         whether banks are connected is unknown; nothing was {what}"
                    ),
                )),
            }
        } else {
            None
        };
        match banks {
            Some(refusal) => {
                if let Some(plaid) = &plaid {
                    plaid.reopen().await;
                }
                Err(refusal)
            }
            None => Ok(()),
        }
    }

    /// Remove ledger `name`: stop it and move its folder aside.
    pub(crate) async fn remove(&self, name: &str) -> Result<RemovedLedger, Refusal> {
        let _busy = self.busy.lock().await;
        Self::folder_name(name)?;
        let folder = self.folder(name);
        let on_disk = folder.symlink_metadata().is_ok();
        // 007: a folder holding bank connections stays: moved aside, its
        // items would stay live at Plaid with nothing left to remove them.
        self.refuse_with_banks(name, &folder, "removed").await?;
        match self.ledgers.take(name).await {
            Some(Taken::Running(Some(running))) => stop(name, *running).await,
            Some(_) => {}
            None if on_disk => {}
            None => {
                return Err(refused(
                    "NO_SUCH_LEDGER",
                    format!("this node has no ledger named \"{name}\""),
                ))
            }
        }
        if !on_disk {
            info!(ledger = %name, "ledger removed; it had no folder");
            return Ok(RemovedLedger {
                name: name.to_owned(),
                moved_to: None,
            });
        }
        match move_aside(&self.ledgers_directory, name, "") {
            Ok(moved) => {
                info!(ledger = %name, moved_to = %moved.display(), "ledger removed");
                Ok(RemovedLedger {
                    name: name.to_owned(),
                    moved_to: Some(moved.display().to_string()),
                })
            }
            Err(error) => {
                let reason = format!(
                    "stopped, but its folder could not be moved aside ({error}); the next boot serves it again"
                );
                error!(ledger = %name, %reason, "ledger not served");
                self.ledgers.insert_failed(name, reason.clone()).await;
                Err(refused(
                    "MOVE_FAILED",
                    format!("ledger \"{name}\" was {reason}"),
                ))
            }
        }
    }

    /// The checks a start-over and a restore share, with nothing changed:
    /// company `name` is in `ledgersDir`, `confirm_name` is its name, no
    /// start-over or restore of it is under way, it is served, and its
    /// `ledger.bean` is not a link (T82 allows one; the archive would hold the
    /// link and leave the file it names in use). Its folder, its books, and
    /// its `ledger.json` as it is.
    async fn books_to_replace(
        &self,
        name: &str,
        confirm_name: &str,
    ) -> Result<(PathBuf, Replaced, String), Refusal> {
        Self::folder_name(name)?;
        if confirm_name != name {
            return Err(refused(
                "NAME_MISMATCH",
                format!("confirmName must be the company's name, \"{name}\"; nothing was changed"),
            ));
        }
        let folder = self.folder(name);
        if crate::start_over::under_way(&folder) {
            return Err(refused(
                "START_OVER_UNDER_WAY",
                format!(
                    "company \"{name}\" is still being started over or restored; restartLedger finishes it"
                ),
            ));
        }
        let Some((books, configuration, node_identifier)) = self.ledgers.books_of(name).await
        else {
            return Err(refused(
                "NO_SUCH_LEDGER",
                format!("this node serves no company named \"{name}\"; nothing was changed"),
            ));
        };
        if Path::new(&configuration.ledger_path)
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(refused(
                "INVALID_INPUT",
                format!("company \"{name}\"'s ledger.bean is a link; archive the file it names by hand; nothing was changed"),
            ));
        }
        let current = std::fs::read_to_string(folder.join(LEDGER_FILE))
            .map_err(|error| refused("INVALID_INPUT", format!("{LEDGER_FILE}: {error}")))?;
        Ok((
            folder,
            Replaced {
                books,
                configuration,
                node_identifier,
            },
            current,
        ))
    }

    /// Archive company `name`'s books and start it on new ones with
    /// `settings` (015), as `how` says: started over (empty books, or its
    /// accounts kept), or an archive's books put back; `banks` says what
    /// becomes of its bank connections (unit 4). What the company keeps — and
    /// the counts of the books archived — is read once it has stopped: a
    /// revoke or grant in flight, or one a peer sent in its last moments, is
    /// in by then, and nothing writes any more.
    async fn replace_books(
        &self,
        name: &str,
        folder: &Path,
        replaced: Replaced,
        settings: String,
        how: Replacement<'_>,
        banks: crate::start_over::Banks,
    ) -> Result<Replacing, Refusal> {
        let (kind, restore) = match how {
            Replacement::StartOver(keep, _) => (keep.as_archive_kind(), None),
            Replacement::Restore(archive) => ("restore", Some(archive)),
        };
        let Replaced {
            books,
            configuration,
            node_identifier,
        } = replaced;
        let at = chrono::Utc::now();
        let archive = crate::start_over::new_archive_identifier(folder, kind, at);
        if let Some(Taken::Running(Some(running))) = self.ledgers.take(name).await {
            stop(name, *running).await;
        }
        let admin_nodes = configuration
            .admin_node_identifiers()
            .ok()
            .flatten()
            .map(|nodes| nodes.into_iter().collect::<std::collections::HashSet<_>>());
        let (kept, mut counts, fits) = {
            let service = books.read().await;
            let (kept, fits) = kept_of(&service, admin_nodes.as_ref(), how);
            (
                kept,
                crate::start_over::count(&service, admin_nodes.as_ref()),
                fits,
            )
        };
        counts.banks = u32::try_from(banks.archived.len()).unwrap_or(u32::MAX);
        drop(books);
        if let Err(message) = fits {
            // Nothing has moved: the company starts again on its own books.
            self.start_again(name, folder).await?;
            return Err(refused("INVALID_INPUT", message));
        }
        let information = crate::start_over::ArchiveInformation {
            kind: kind.to_owned(),
            at: at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            node_identifier,
            mesh_identifier: configuration.peer_to_peer.mesh_identifier.clone(),
            by: Some("operator".to_owned()),
            counts: Some(counts),
        };
        let (people, accounts) = (kept.people.len(), kept.accounts.len());
        let begun = {
            let (folder, archive, information, restore) = (
                folder.to_path_buf(),
                archive.clone(),
                information.clone(),
                restore.map(str::to_owned),
            );
            tokio::task::spawn_blocking(move || {
                crate::start_over::begin(
                    &folder,
                    &archive,
                    information,
                    settings,
                    kept,
                    restore.as_deref(),
                    banks,
                )
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
        };
        if let Err(error) = begun {
            let reason = format!(
                "stopped while its books were being archived ({error}); restartLedger finishes it"
            );
            error!(ledger = %name, %reason, "ledger not served");
            self.ledgers.insert_failed(name, reason.clone()).await;
            return Err(refused(
                "MOVE_FAILED",
                format!("company \"{name}\" was {reason}"),
            ));
        }
        info!(ledger = %name, %archive, restored = ?restore, "books archived; starting again");
        let bytes = crate::start_over::archive_folder(folder, &archive)
            .map_or(0, |path| crate::start_over::archive_size(&path));
        let ledger = self.start_again(name, folder).await?;
        Ok(Replacing {
            ledger,
            archive: LedgerArchive::of(archive, information, bytes),
            people,
            accounts,
        })
    }

    /// Start company `name`'s books over (015): archive them, and start it on
    /// new books in a new mesh, with a new node id, keeping its people (each
    /// key still works), its label, its fiscal year start, and what `keep`
    /// says. `confirm_name` must be `name`. Refused, with nothing changed, for
    /// the config file's company, a company not served, or new settings that
    /// would not load. This server's bank connections (unit 4) are kept, each
    /// fetched again at once, for `FETCH_AGAIN`; otherwise removed — only
    /// with `remove_banks`, after every check, before the books move: the
    /// one step a restore can't undo.
    pub(crate) async fn start_over(
        &self,
        name: &str,
        keep: StartOverKeep,
        confirm_name: &str,
        remove_banks: bool,
    ) -> Result<StartedOver, Refusal> {
        let _busy = self.busy.lock().await;
        let (folder, replaced, current) = self.books_to_replace(name, confirm_name).await?;
        let settings = crate::start_over::new_books_settings(&current)
            .map_err(|message| refused("INVALID_INPUT", message))?;
        self.check_settings(name, &settings).await?;
        let banks = self.banks_of(name, &folder).await?;
        let connections = banks
            .as_ref()
            .map(|(_, connections)| connections.clone())
            .unwrap_or_default();
        let dropped: BTreeSet<String> = if keep == StartOverKeep::DropBankAccounts {
            connections
                .iter()
                .flat_map(|connection| &connection.accounts)
                .filter_map(|account| account.ledger_account.clone())
                .collect()
        } else {
            BTreeSet::new()
        };
        let how = Replacement::StartOver(keep, &dropped);
        let mut removed_banks = Vec::new();
        if keep.keeps_banks() {
            self.close_plaid(name).await;
        } else {
            if let Some((plaid, connections)) = &banks {
                if !remove_banks {
                    let names = bank_names(connections);
                    return Err(refused_for_banks(
                        format!(
                            "company \"{name}\" has bank connections on this server: {}. \
                             This option removes them at Plaid, for good: no restore brings \
                             them back. Pass removeBanks: true to remove them, or keep them \
                             with FETCH_AGAIN; nothing was changed",
                            names.join(", ")
                        ),
                        Some(BanksHeld::Named(names)),
                    ));
                }
                // Every check before the one step a restore can't undo.
                let fits = {
                    let service = replaced.books.read().await;
                    kept_of(&service, None, how).1
                };
                fits.map_err(|message| {
                    refused("INVALID_INPUT", format!("{message}; nothing was changed"))
                })?;
                removed_banks = remove_every_bank(name, plaid, connections).await?;
            }
            // A bank connected meanwhile stops it here, with the books as
            // they were.
            self.refuse_with_banks(name, &folder, "archived")
                .await
                .map_err(|refusal| with_banks_removed(refusal, &removed_banks))?;
        }
        let Replacing {
            ledger,
            archive,
            people,
            accounts,
        } = self
            .replace_books(
                name,
                &folder,
                replaced,
                settings,
                how,
                crate::start_over::Banks {
                    archived: connections,
                    forget_cursors: keep.keeps_banks(),
                    mappings: Vec::new(),
                },
            )
            .await
            .map_err(|refusal| with_banks_removed(refusal, &removed_banks))?;
        if keep.keeps_banks() {
            self.ledgers.synchronize_banks(name).await;
        }
        Ok(StartedOver {
            ledger,
            archive,
            people,
            accounts,
            removed_banks,
        })
    }

    /// Company `name`'s bank connections on this server (015 unit 4): its
    /// Plaid service and the connections it holds, or none. Refused, with
    /// nothing changed, when it holds some that can't be changed here: Plaid
    /// is off for it on this server (`BANKS_CONNECTED`), or its secret store
    /// can't be read (`BANKS_UNKNOWN`).
    async fn banks_of(
        &self,
        name: &str,
        folder: &Path,
    ) -> Result<
        Option<(
            Arc<crate::plaid::PlaidService>,
            Vec<crate::plaid::BankConnection>,
        )>,
        Refusal,
    > {
        let unknown = |error: String| {
            refused(
                "BANKS_UNKNOWN",
                format!(
                    "company \"{name}\": its secret store cannot be read ({error}), so whether \
                     banks are connected is unknown; nothing was changed"
                ),
            )
        };
        let count = crate::plaid::connected_item_count(folder)
            .map_err(|error| unknown(error.to_string()))?;
        if count == 0 {
            return Ok(None);
        }
        let Some(plaid) = self.ledgers.plaid_of(name).await else {
            return Err(refused_for_banks(
                format!(
                    "company \"{name}\" has {count} bank connection(s), but Plaid isn't on for \
                     it on this server, so they can be neither removed nor kept; turn \
                     plaid.enabled on first; nothing was changed"
                ),
                Some(BanksHeld::PlaidOff),
            ));
        };
        let connections = plaid
            .connections()
            .await
            .map_err(|error| unknown(error.to_string()))?;
        Ok(Some((plaid, connections)))
    }

    /// Close company `name`'s bank connections for the stop that follows,
    /// once the connects and disconnects under way have finished, as
    /// [`Self::refuse_with_banks`] does, refusing nothing.
    async fn close_plaid(&self, name: &str) {
        if let Some(plaid) = self.ledgers.plaid_of(name).await {
            plaid.close().await;
        }
    }

    /// Put company `name`'s archive `archive` back (015 unit 2): its current
    /// books archived (kind `restore`), the archive's books, node key and
    /// mesh made current, and the company's people as they are now — anyone
    /// added or changed since written, anyone gone since revoked — with its
    /// label and fiscal year start. Refused, with nothing changed, as a
    /// start-over is, and for an archive that isn't one (`NO_SUCH_ARCHIVE`),
    /// whose mesh or node id another company has (`LEDGER_CONFLICT`), or
    /// whose `auth.adminNodes` leave this server out (`NOT_AN_ADMIN_NODE`:
    /// no server would count the people it writes).
    pub(crate) async fn restore(
        &self,
        name: &str,
        archive: &str,
        confirm_name: &str,
    ) -> Result<RestoredArchive, Refusal> {
        let _busy = self.busy.lock().await;
        let (folder, replaced, current) = self.books_to_replace(name, confirm_name).await?;
        let no_such = || {
            refused(
                "NO_SUCH_ARCHIVE",
                format!("company \"{name}\" has no archive \"{archive}\"; nothing was changed"),
            )
        };
        let path = crate::start_over::archive_folder(&folder, archive).ok_or_else(no_such)?;
        let information =
            crate::start_over::archive_information(&folder, archive).ok_or_else(no_such)?;
        let archived = std::fs::read_to_string(path.join(LEDGER_FILE)).map_err(|error| {
            refused(
                "INVALID_INPUT",
                format!("the archive's {LEDGER_FILE}: {error}; nothing was changed"),
            )
        })?;
        let settings = crate::start_over::restored_settings(&current, &archived)
            .map_err(|message| refused("INVALID_INPUT", message))?;
        // Books that could not start are never put back: the company would
        // be left unserved, and no restore could undo it.
        let archived_node = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || crate::start_over::check_archived_books(&path))
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
                .map_err(|error| {
                    refused("INVALID_INPUT", format!("{error}; nothing was changed"))
                })?
        };
        // M-2: one node id in two meshes would tie them together.
        if let Some(node) = &archived_node {
            let other = self
                .node
                .node_identifiers
                .lock()
                .expect("node ids lock")
                .get(node)
                .filter(|other| *other != name)
                .cloned();
            if let Some(other) = other {
                return Err(refused(
                    "LEDGER_CONFLICT",
                    format!("the archive's node key is company \"{other}\"'s: one node id in two meshes would tie them together; nothing was changed"),
                ));
            }
        }
        if let Some(nodes) = crate::start_over::admin_nodes_of(&archived) {
            if !archived_node
                .as_ref()
                .is_some_and(|node| nodes.contains(node))
            {
                return Err(refused(
                    "NOT_AN_ADMIN_NODE",
                    "the archive's auth.adminNodes leave this server's node id out, so no server would count the people it writes into the restored books; restore it on one of its admin nodes; nothing was changed".to_owned(),
                ));
            }
        }
        self.check_settings(name, &settings).await?;
        let mappings = crate::start_over::archived_banks(&path).map_err(|message| {
            refused("INVALID_INPUT", format!("{message}; nothing was changed"))
        })?;
        let connections = self
            .banks_of(name, &folder)
            .await?
            .map(|(_, connections)| connections)
            .unwrap_or_default();
        self.close_plaid(name).await;
        let restored = LedgerArchive::of(
            archive.to_owned(),
            information,
            crate::start_over::archive_size(&path),
        );
        let Replacing {
            ledger,
            archive: replaced_archive,
            people,
            ..
        } = self
            .replace_books(
                name,
                &folder,
                replaced,
                settings,
                Replacement::Restore(archive),
                crate::start_over::Banks {
                    archived: connections,
                    forget_cursors: true,
                    mappings,
                },
            )
            .await?;
        Ok(RestoredArchive {
            ledger,
            restored,
            archive: replaced_archive,
            people,
        })
    }

    /// Delete company `name`'s archive `archive` for good (015 unit 2).
    /// `confirm_name` must be `name`. Refused while a start-over or restore
    /// is under way, which may be putting it back.
    pub(crate) async fn delete_archive(
        &self,
        name: &str,
        archive: &str,
        confirm_name: &str,
    ) -> Result<LedgerArchive, Refusal> {
        let _busy = self.busy.lock().await;
        let folder = self.company_folder(name)?;
        if confirm_name != name {
            return Err(refused(
                "NAME_MISMATCH",
                format!("confirmName must be the company's name, \"{name}\"; nothing was deleted"),
            ));
        }
        if crate::start_over::under_way(&folder) {
            return Err(refused(
                "START_OVER_UNDER_WAY",
                format!(
                    "company \"{name}\" is still being started over or restored; restartLedger finishes it"
                ),
            ));
        }
        let (Some(path), Some(information)) = (
            crate::start_over::archive_folder(&folder, archive),
            crate::start_over::archive_information(&folder, archive),
        ) else {
            return Err(refused(
                "NO_SUCH_ARCHIVE",
                format!("company \"{name}\" has no archive \"{archive}\"; nothing was deleted"),
            ));
        };
        let deleted = LedgerArchive::of(
            archive.to_owned(),
            information,
            crate::start_over::archive_size(&path),
        );
        let (folder, identifier) = (folder.clone(), archive.to_owned());
        tokio::task::spawn_blocking(move || {
            crate::start_over::delete_archive(&folder, &identifier)
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
        .map_err(|error| refused("DELETE_FAILED", error))?;
        info!(ledger = %name, %archive, "archive deleted");
        Ok(deleted)
    }

    /// Company `name`'s folder, when it has one with a `ledger.json`.
    fn company_folder(&self, name: &str) -> Result<PathBuf, Refusal> {
        Self::folder_name(name)?;
        let folder = self.folder(name);
        if folder.join(LEDGER_FILE).is_file() {
            Ok(folder)
        } else {
            Err(refused(
                "NO_SUCH_LEDGER",
                format!("this node has no company named \"{name}\""),
            ))
        }
    }

    /// The archives of company `name`, newest first (015). An archive unit
    /// 1 made has its counts worked out the first time it is listed. Under
    /// `busy`, as a restore or delete is: one reading an archive while a
    /// restore moved it away would make a file there.
    pub(crate) async fn archives(&self, name: &str) -> Result<Vec<LedgerArchive>, Refusal> {
        let _busy = self.busy.lock().await;
        let folder = self.company_folder(name)?;
        tokio::task::spawn_blocking(move || {
            crate::start_over::fill_counts(&folder);
            crate::start_over::archives(&folder)
                .into_iter()
                .map(|(identifier, information)| {
                    let bytes = crate::start_over::archive_folder(&folder, &identifier)
                        .map_or(0, |path| crate::start_over::archive_size(&path));
                    LedgerArchive::of(identifier, information, bytes)
                })
                .collect()
        })
        .await
        .map_err(|error| refused("INTERNAL", error.to_string()))
    }

    /// Company `name`'s archive `archive` as a file (015 unit 2): its `.bean`
    /// as stored, or a clean Beancount file of it. Under `busy`, as
    /// [`Self::archives`] is.
    pub(crate) async fn archive_file(
        &self,
        name: &str,
        archive: &str,
        form: ArchiveFileForm,
    ) -> Result<String, Refusal> {
        let _busy = self.busy.lock().await;
        let folder = self.company_folder(name)?;
        if crate::start_over::archive_folder(&folder, archive).is_none() {
            return Err(refused(
                "NO_SUCH_ARCHIVE",
                format!("company \"{name}\" has no archive \"{archive}\""),
            ));
        }
        let (identifier, title) = (archive.to_owned(), name.to_owned());
        let form = match form {
            ArchiveFileForm::AsStored => crate::start_over::ArchiveFile::AsStored,
            ArchiveFileForm::Clean => crate::start_over::ArchiveFile::Clean,
        };
        tokio::task::spawn_blocking(move || {
            crate::start_over::archive_file(&folder, &identifier, form, &title)
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
        .map_err(|error| refused("READ_FAILED", error))
    }

    /// Whether `settings` would load as company `name`'s `ledger.json`
    /// beside the other ledgers: written aside, read, and removed.
    async fn check_settings(&self, name: &str, settings: &str) -> Result<(), Refusal> {
        let staging = {
            let (directory, name, settings) = (
                self.ledgers_directory.clone(),
                name.to_owned(),
                settings.to_owned(),
            );
            tokio::task::spawn_blocking(move || write_staging(&directory, &name, &settings))
                .await
                .map_err(|error| refused("INVALID_INPUT", error.to_string()))?
                .map_err(|error| {
                    refused(
                        "INVALID_INPUT",
                        format!("checking the new settings: {error}"),
                    )
                })?
        };
        let loaded = LedgerConfiguration::load_folder(&staging);
        if let Err(error) = std::fs::remove_dir_all(&staging) {
            error!(%error, path = %staging.display(), "could not remove the settings checked aside");
        }
        let configuration = loaded.map_err(|error| {
            refused(
                "INVALID_INPUT",
                format!("the new books' settings would not load: {error}"),
            )
        })?;
        match self.conflict(name, &configuration).await {
            Some(reason) => Err(refused("LEDGER_CONFLICT", reason)),
            None => Ok(()),
        }
    }

    /// Start stopped company `name` from its folder and serve it; a start
    /// refused is held as failed, with the reason.
    async fn start_again(&self, name: &str, folder: &Path) -> Result<LedgerInformation, Refusal> {
        let not_served = |reason: String| async move {
            error!(ledger = %name, %reason, "ledger not served");
            self.ledgers.insert_failed(name, reason.clone()).await;
            refused(
                "START_FAILED",
                format!("company \"{name}\" was stopped and not served again: {reason}"),
            )
        };
        let configuration = match LedgerConfiguration::load_folder(folder) {
            Ok(configuration) => configuration,
            Err(error) => return Err(not_served(error.to_string()).await),
        };
        match ledger_runtime::start(name, &configuration, &self.node).await {
            Ok(running) => self.serve(name, running).await,
            Err(ledger_runtime::StartFailed) => {
                Err(not_served("it could not start; the node's log says why".to_owned()).await)
            }
        }
    }

    /// Restart folder ledger `name` from its `ledger.json`. Settings that do
    /// not load, or conflict with another ledger, are refused before anything
    /// stops: the ledger keeps serving as it was.
    pub(crate) async fn restart(&self, name: &str) -> Result<LedgerInformation, Refusal> {
        let _busy = self.busy.lock().await;
        self.restart_locked(name).await
    }

    /// [`Self::restart`] for a caller that holds `busy`.
    async fn restart_locked(&self, name: &str) -> Result<LedgerInformation, Refusal> {
        Self::folder_name(name)?;
        let folder = self.folder(name);
        if !folder.join(LEDGER_FILE).is_file() {
            return Err(refused(
                "NO_SUCH_LEDGER",
                format!(
                    "ledger \"{name}\" has no {LEDGER_FILE} in ledgersDir ({})",
                    folder.display()
                ),
            ));
        }
        // 015: a start-over cut short is finished first, as at boot.
        crate::start_over::finish_files(&folder).map_err(|error| refused("MOVE_FAILED", error))?;
        let configuration = LedgerConfiguration::load_folder(&folder)
            .map_err(|error| refused("INVALID_INPUT", error.to_string()))?;
        if let Some(reason) = self.conflict(name, &configuration).await {
            return Err(refused("LEDGER_CONFLICT", reason));
        }
        if let Some(Taken::Running(Some(running))) = self.ledgers.take(name).await {
            stop(name, *running).await;
        }
        match ledger_runtime::start(name, &configuration, &self.node).await {
            Ok(running) => self.serve(name, running).await,
            Err(ledger_runtime::StartFailed) => {
                let reason = "it could not start; the node's log says why".to_owned();
                self.ledgers.insert_failed(name, reason.clone()).await;
                Err(refused(
                    "START_FAILED",
                    format!("ledger \"{name}\" was stopped and not served again: {reason}"),
                ))
            }
        }
    }
    /// An invitation to company `name`'s mesh (step 5): its `meshId` and
    /// topic, this node's id for it and `host` with its port — the address
    /// other servers reach it by —, every other server of the mesh (its
    /// `bootstrapEndpointIds`, with their `peerAddresses`), and the mesh's
    /// relay, `auth.adminNodes` and format. The company must be served, sign,
    /// and listen on a fixed port.
    pub(crate) async fn invite(&self, name: &str, host: &str) -> Result<String, Refusal> {
        Self::folder_name(name)?;
        let configuration = self
            .ledgers
            .served_configurations("")
            .await
            .into_iter()
            .find(|(served, _)| served == name)
            .map(|(_, configuration)| configuration)
            .ok_or_else(|| {
                refused(
                    "NO_SUCH_LEDGER",
                    format!("this node serves no ledger named \"{name}\""),
                )
            })?;
        let node_identifier = self
            .ledgers
            .states()
            .await
            .into_iter()
            .find(|state| state.name == name)
            .and_then(|state| state.node_identifier);
        let port = crate::ledgers::fixed_listen_port(&configuration);
        let (Some(node_identifier), Some(port), true) =
            (node_identifier, port, configuration.signing.enabled)
        else {
            return Err(refused(
                "INVALID_INPUT",
                format!(
                    "ledger \"{name}\" cannot be joined: it needs signing and P2P on, on a fixed p2p.listenPort (a company added with --new-mesh has them)"
                ),
            ));
        };
        let peers = configuration
            .peer_to_peer
            .bootstrap_endpoint_identifiers
            .iter()
            .filter(|peer| **peer != node_identifier)
            .map(|peer| mesh_invite::MeshPeer {
                node_identifier: peer.clone(),
                addresses: configuration
                    .peer_to_peer
                    .peer_addresses
                    .get(peer)
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();
        let relay_url = (configuration.peer_to_peer.relay_mode == "custom")
            .then(|| configuration.peer_to_peer.relay_url.clone())
            .flatten();
        let line = MeshLine {
            swarm_topic: Some(configuration.peer_to_peer.swarm_topic.clone()),
            peers,
            relay_url,
            admin_nodes: configuration.admin_nodes.clone(),
            format: Some(mesh_invite::MeshFormat {
                wire2: configuration.format.wire2,
                idv2: configuration.format.idv2,
            }),
            ..MeshLine::reply(
                name,
                configuration.peer_to_peer.signature_domain(),
                node_identifier,
                mesh_invite::address(host, port)?,
            )
        };
        Ok(mesh_invite::encode(INVITE_PREFIX, &line))
    }

    /// Join the company `invitation` invites to (step 5): added here in its
    /// mesh on a free port of `ports`, every server it names a peer; the reply
    /// is for each of those servers' operators to accept, `host` this node's
    /// address. Also the node ids it now trusts, for the operators to compare.
    pub(crate) async fn join(
        &self,
        invitation: &str,
        host: &str,
        ports: &str,
    ) -> Result<(LedgerInformation, String, Vec<String>), Refusal> {
        let invitation = mesh_invite::decode(INVITE_PREFIX, invitation)?;
        // The address is checked before anything is added.
        mesh_invite::address(host, 1)?;
        if self.ledgers.states().await.iter().any(|state| {
            state.node_identifier.as_deref() == Some(invitation.node_identifier.as_str())
        }) {
            return Err(refused(
                "INVALID_INPUT",
                "this node wrote that invitation: give it to the server that is to join",
            ));
        }
        let joined = self
            .add_joined(
                &invitation.ledger,
                None,
                Some(ports),
                Some(&invitation),
                None,
            )
            .await?;
        let (Some(node_identifier), Some(port)) =
            (joined.node_identifier.clone(), joined.listen_port)
        else {
            return Err(refused(
                "START_FAILED",
                format!(
                    "ledger \"{}\" was added and is served, but without a node id or fixed port to reply with",
                    joined.name
                ),
            ));
        };
        let reply = mesh_invite::encode(
            REPLY_PREFIX,
            &MeshLine::reply(
                &invitation.ledger,
                &invitation.mesh_identifier,
                node_identifier,
                mesh_invite::address(host, port)?,
            ),
        );
        let trusts = invitation
            .servers()
            .into_iter()
            .map(|peer| peer.node_identifier)
            .collect();
        Ok((joined, reply, trusts))
    }

    /// Folder ledger `name`'s `ledger.json` and its text, for a change that
    /// writes it: read through the checked reader, and refused when it is a
    /// link, which renaming over it would replace.
    fn settings_to_edit(&self, name: &str) -> Result<(PathBuf, String), Refusal> {
        Self::folder_name(name)?;
        let file = self.folder(name).join(LEDGER_FILE);
        match file.symlink_metadata() {
            Err(_) => {
                return Err(refused(
                    "NO_SUCH_LEDGER",
                    format!(
                        "this node has no ledger named \"{name}\" (no {})",
                        file.display()
                    ),
                ))
            }
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(refused(
                    "INVALID_INPUT",
                    format!(
                    "{} is a link: change the file it points at by hand, and restart \"{name}\"",
                    file.display()
                ),
                ))
            }
            Ok(_) => {}
        }
        let (_handle, text) = crate::config::read_configuration_file(&file)
            .map_err(|error| refused("INVALID_INPUT", format!("{}: {error}", file.display())))?;
        Ok((file, text))
    }

    /// What this server calls company `name`'s peer `node_identifier` (011
    /// unit 15): written to its `ledger.json` as [`Self::accept`] writes, and
    /// shown by its `meshPeers` at once, with no restart. Settings that do not
    /// load already are refused, so this never hides a fault that is not its
    /// own. Only a listed peer is named; any is cleared.
    pub(crate) async fn set_peer_details(
        &self,
        name: &str,
        node_identifier: &str,
        details: Result<crate::mesh_peers::PeerDetails, String>,
    ) -> Result<PeerDetailsSet, Refusal> {
        let _busy = self.busy.lock().await;
        let details = details.map_err(|message| refused("INVALID_INPUT", message))?;
        let peer: iroh::EndpointId = node_identifier.trim().parse().map_err(|_| {
            refused(
                "INVALID_INPUT",
                format!("{node_identifier:?} is not a node id"),
            )
        })?;
        let (file, old) = self.settings_to_edit(name)?;
        let configuration = LedgerConfiguration::load_folder(&self.folder(name))
            .map_err(|error| refused("INVALID_INPUT", error.to_string()))?;
        let listed = configuration
            .peer_to_peer
            .bootstrap_endpoint_identifiers
            .iter()
            .any(|listed| listed.parse::<iroh::EndpointId>().ok() == Some(peer));
        // A shared list may hold this server's own id, which is no peer.
        let own = self
            .ledgers
            .states()
            .await
            .into_iter()
            .any(|state| state.name == name && state.node_identifier == Some(peer.to_string()));
        if (own || !listed) && !details.is_empty() {
            return Err(refused(
                "NO_SUCH_PEER",
                format!("{peer} is not one of \"{name}\"'s peers (meshPeers lists them)"),
            ));
        }
        let new = crate::mesh_peers::with_details(&old, peer, &details)?;
        write_settings(&file, &new).map_err(|error| {
            refused(
                "WRITE_FAILED",
                format!("could not write {}: {error}", file.display()),
            )
        })?;
        if let Some(mesh_peers) = self.ledgers.mesh_peers_of(name).await {
            mesh_peers.set_details(peer, details.clone());
        }
        Ok(PeerDetailsSet {
            node_identifier: peer.to_string(),
            name: details.name,
            web_address: details.web_address,
        })
    }

    /// Accept a reply to an invitation (step 5), on every server already in
    /// the company's mesh: the replying node joins the company's peers in its
    /// `ledger.json` — read through the checked reader, written aside and
    /// renamed over it — and the company restarts with it. Settings the
    /// restart refuses before it stops the company put the old file back: it
    /// serves on as it was. Also the node and address now trusted, for the
    /// operator to compare with the other side's.
    pub(crate) async fn accept(
        &self,
        reply: &str,
    ) -> Result<(LedgerInformation, MeshLine), Refusal> {
        let _busy = self.busy.lock().await;
        let reply = mesh_invite::decode(REPLY_PREFIX, reply)?;
        let name = reply.ledger.clone();
        let (file, old) = self.settings_to_edit(&name)?;
        if self
            .ledgers
            .states()
            .await
            .iter()
            .any(|state| state.node_identifier.as_deref() == Some(reply.node_identifier.as_str()))
        {
            return Err(refused(
                "INVALID_INPUT",
                "that reply is from this node itself: give it to the server that wrote the invitation",
            ));
        }
        let new = mesh_invite::with_peer(&old, &reply)?;
        write_settings(&file, &new).map_err(|error| {
            refused(
                "START_FAILED",
                format!("could not write {}: {error}", file.display()),
            )
        })?;
        match self.restart_locked(&name).await {
            Ok(information) => Ok((information, reply)),
            Err(refusal)
                if refusal.code == "INVALID_INPUT" || refusal.code == "LEDGER_CONFLICT" =>
            {
                if let Err(error) = write_settings(&file, &old) {
                    error!(%error, ledger = %name, "could not put the ledger's old ledger.json back");
                }
                Err(refusal)
            }
            // START_FAILED: stopped and not started again, its file with the
            // new peer — which cannot itself stop a start; the log says why.
            Err(refusal) => Err(refusal),
        }
    }
}

/// `refusal` of `change` to company `name`, in the node's log: a start-over
/// or a restore can outlast its request, and whoever asked is then told to
/// look there (015 unit 5).
fn logged(change: &str, name: &str, refusal: Refusal) -> Refusal {
    warn!(
        ledger = ?name,
        code = refusal.code,
        "{change} refused: {:?}",
        refusal.message
    );
    refusal
}

/// `refusal`, saying which banks were removed before it came, when some
/// were: that is for good, whatever stopped the start-over after.
fn with_banks_removed(refusal: Refusal, removed: &[String]) -> Refusal {
    if removed.is_empty() {
        return refusal;
    }
    Refusal {
        message: format!(
            "{}; the bank connections removed before it, for good: {}",
            refusal.message,
            removed.join(", ")
        ),
        ..refusal
    }
}

/// Each connection's bank by name, or by its item id when it has none.
fn bank_names(connections: &[crate::plaid::BankConnection]) -> Vec<String> {
    connections
        .iter()
        .map(|connection| {
            connection
                .institution_name
                .clone()
                .unwrap_or_else(|| connection.item_identifier.clone())
        })
        .collect()
}

/// What a `BANKS_CONNECTED` refusal can say of the banks (024): their names
/// from the company's Plaid service, `PlaidOff` when none runs here, or
/// nothing when its connections can't be read or it lists none (the refusal
/// still comes, from the store's count, and a reader is offered no empty
/// list to remove).
async fn banks_held_by(plaid: Option<&crate::plaid::PlaidService>) -> Option<BanksHeld> {
    let Some(plaid) = plaid else {
        return Some(BanksHeld::PlaidOff);
    };
    match plaid.connections().await {
        Ok(connections) if connections.is_empty() => None,
        Ok(connections) => Some(BanksHeld::Named(bank_names(&connections))),
        Err(error) => {
            warn!(%error, "a refusal's bank connections can't be read: named in no extension");
            None
        }
    }
}

/// Remove each of `connections` from company `name`, at Plaid then here
/// (015 unit 4), as `disconnectBank` does: their names. The first Plaid
/// refuses stops it (`BANK_REMOVE_FAILED`), naming those removed already;
/// the books haven't moved.
async fn remove_every_bank(
    name: &str,
    plaid: &Arc<crate::plaid::PlaidService>,
    connections: &[crate::plaid::BankConnection],
) -> Result<Vec<String>, Refusal> {
    let mut removed = Vec::new();
    for (connection, bank) in connections.iter().zip(bank_names(connections)) {
        if let Err(error) = plaid.disconnect(connection.item_identifier.clone()).await {
            let already = if removed.is_empty() {
                "none was removed".to_owned()
            } else {
                format!("removed already, for good: {}", removed.join(", "))
            };
            return Err(refused(
                "BANK_REMOVE_FAILED",
                format!(
                    "company \"{name}\": {bank} could not be removed at Plaid ({error}); \
                     {already}; the books were not changed"
                ),
            ));
        }
        info!(ledger = %name, %bank, "bank removed for a start-over");
        removed.push(bank);
    }
    Ok(removed)
}

/// What `how` keeps of `service`'s books (015) — the people as `admin_nodes`
/// fold them, the label, the fiscal year start, the app's dimensions, and
/// for an option that keeps accounts those open now but the ones it drops —
/// and whether all of it can be written into new books
/// ([`crate::start_over::check_kept`]).
fn kept_of(
    service: &ledger::service::LedgerService,
    admin_nodes: Option<&std::collections::HashSet<String>>,
    how: Replacement<'_>,
) -> (crate::start_over::Kept, Result<(), String>) {
    let mut kept = crate::start_over::read_kept(service, admin_nodes);
    if let Replacement::StartOver(keep, dropped) = how {
        if keep.keeps_accounts() {
            kept.accounts = crate::start_over::read_accounts(service)
                .into_iter()
                .filter(|account| !dropped.contains(&account.account))
                .collect();
        }
    }
    let fits = crate::start_over::check_kept(service, &kept);
    (kept, fits)
}

/// Write `text` over `file` — aside, synced, then renamed over it — so a
/// crash leaves the old settings or the new, never half of them. The aside
/// file is new: one left behind is removed first (a link included, never
/// followed), and `create_new` refuses whatever appears there meanwhile.
/// Text past what the settings reader takes is refused, the old file kept.
pub(crate) fn write_settings(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if text.len() as u64 > crate::config::MAXIMUM_CONFIGURATION_FILE_BYTES {
        return Err(std::io::Error::other(
            "the new settings are larger than the node reads",
        ));
    }
    let aside = file.with_extension("json.writing");
    match std::fs::remove_file(&aside) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&aside)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(&aside, file)?;
    if let Some(parent) = file.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

/// Stop `running`, logging under its name.
async fn stop(name: &str, running: RunningLedger) {
    running
        .stop()
        .instrument(tracing::info_span!("ledger", ledger = %name))
        .await;
}

/// The UDP ports a new mesh may take, `FROM-TO` (inclusive): the range the
/// server's firewall admits for its ledgers (the installer's 4433–4532).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PortRange {
    from: u16,
    to: u16,
}

impl PortRange {
    pub(crate) fn parse(text: &str) -> Result<Self, Refusal> {
        let bad = || {
            refused(
                "INVALID_INPUT",
                format!("{text:?} is not a port range: FROM-TO, such as 4433-4532"),
            )
        };
        let (from, to) = text.split_once('-').ok_or_else(bad)?;
        let (from, to) = (
            from.parse::<u16>().map_err(|_| bad())?,
            to.parse::<u16>().map_err(|_| bad())?,
        );
        if from == 0 || from > to {
            return Err(bad());
        }
        Ok(PortRange { from, to })
    }
}

/// Whether nothing on this host holds UDP `port` (all addresses, IPv4): the
/// one a new ledger's endpoint binds.
fn datagram_port_is_free(port: u16) -> bool {
    std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

/// A random (version 4) UUID, from the CSPRNG the node's keys come from.
pub(crate) fn uuid_version_four() -> String {
    let bytes = zeroize::Zeroizing::new(iroh::SecretKey::generate().to_bytes());
    let mut uuid_bytes: [u8; 16] = bytes[..16].try_into().expect("16 bytes");
    uuid_bytes[6] = (uuid_bytes[6] & 0x0f) | 0x40;
    uuid_bytes[8] = (uuid_bytes[8] & 0x3f) | 0x80;
    let hexadecimal = hex::encode(uuid_bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hexadecimal[..8],
        &hexadecimal[8..12],
        &hexadecimal[12..16],
        &hexadecimal[16..20],
        &hexadecimal[20..]
    )
}

/// The lowest port in `range` that is not `taken` and that nothing on the
/// host holds (`free`); none is `LEDGER_CONFLICT`.
fn free_port(
    range: PortRange,
    taken: &std::collections::HashSet<u16>,
    free: impl Fn(u16) -> bool,
) -> Result<u16, Refusal> {
    (range.from..=range.to)
        .find(|port| !taken.contains(port) && free(*port))
        .ok_or_else(|| {
            refused(
                "LEDGER_CONFLICT",
                format!(
                    "no free UDP port in {}-{}: every one is a ledger's or in use",
                    range.from, range.to
                ),
            )
        })
}

/// A company's `ledger.json` in a mesh of its own (005 step 4): signing and
/// P2P on, a fresh `meshId` and `swarmTopic`, the lowest port in `range`
/// that no served ledger has and nothing on the host holds (`free`), and
/// `relayMode: "disabled"` — it has no peers yet, so nothing to reach, and
/// never n0, a folder's default. Its peers come with a join (step 5).
pub(crate) fn new_mesh_settings(
    range: PortRange,
    taken: &std::collections::HashSet<u16>,
    free: impl Fn(u16) -> bool,
) -> Result<String, Refusal> {
    let port = free_port(range, taken, free)?;
    let settings = serde_json::json!({
        "signing": { "enabled": true },
        "p2p": {
            "enabled": true,
            "meshId": uuid_version_four(),
            "swarmTopic": format!("openledger/{}", uuid_version_four()),
            "relayMode": "disabled",
            "listenPort": port,
            "bootstrapEndpointIds": [],
        },
    });
    Ok(serde_json::to_string_pretty(&settings).expect("JSON") + "\n")
}

/// Write `<ledgers_directory>/.adding-<name>-…/ledger.json` (folder 0700, file
/// 0600), synced, and return the folder.
fn write_staging(ledgers_directory: &Path, name: &str, settings: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if !ledgers_directory.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(ledgers_directory)?;
    }
    let nanoseconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let staging = ledgers_directory.join(format!(
        ".adding-{name}-{}-{nanoseconds}",
        std::process::id()
    ));
    std::fs::DirBuilder::new().mode(0o700).create(&staging)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staging.join(LEDGER_FILE))?;
    file.write_all(settings.as_bytes())?;
    file.sync_all()?;
    Ok(staging)
}

/// Rename `from` to `to` — which must not exist — and sync the directory
/// that holds them, so the rename is on disk before the ledger starts.
fn place(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} exists", to.display()),
        ));
    }
    std::fs::File::open(from)?.sync_all()?;
    std::fs::rename(from, to)?;
    if let Some(parent) = to.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

/// Move ledger `name`'s folder to `<ledgers_dir>/.removed/<name>-<UTC
/// time><tag>` (`-2`, `-3`… after it if that is taken) and return where.
fn move_aside(ledgers_directory: &Path, name: &str, tag: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let removed = ledgers_directory.join(".removed");
    if !removed.exists() {
        std::fs::DirBuilder::new().mode(0o700).create(&removed)?;
    }
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let base = format!("{name}-{stamp}{tag}");
    let mut target = removed.join(&base);
    let mut next = 2;
    while target.symlink_metadata().is_ok() {
        target = removed.join(format!("{base}-{next}"));
        next += 1;
    }
    std::fs::rename(ledgers_directory.join(name), &target)?;
    std::fs::File::open(&removed)?.sync_all()?;
    std::fs::File::open(ledgers_directory)?.sync_all()?;
    Ok(target)
}

fn admin<'a>(context: &Context<'a>) -> &'a Arc<NodeAdmin> {
    context.data_unchecked::<Arc<NodeAdmin>>()
}

pub(crate) struct NodeQuery;

#[Object]
impl NodeQuery {
    /// Every ledger the node holds, by name: served, or refused and why.
    async fn ledgers(&self, context: &Context<'_>) -> Vec<LedgerInformation> {
        admin(context)
            .ledgers
            .labelled_states()
            .await
            .into_iter()
            .map(LedgerInformation::from)
            .collect()
    }

    /// Company `name`'s archived books (015), newest first.
    async fn ledger_archives(
        &self,
        context: &Context<'_>,
        name: String,
    ) -> async_graphql::Result<Vec<LedgerArchive>> {
        admin(context)
            .archives(&name)
            .await
            .map_err(Refusal::into_error)
    }

    /// Company `name`'s archive `archive` as a file (015 unit 2): `AS_STORED`,
    /// the `.bean` as archived, or `CLEAN`, a clean Beancount file of it.
    /// `NO_SUCH_ARCHIVE` for an archive that isn't one; `READ_FAILED` for
    /// books that don't read.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn ledger_archive_file(
        &self,
        context: &Context<'_>,
        name: String,
        archive: String,
        form: ArchiveFileForm,
    ) -> async_graphql::Result<String> {
        admin(context)
            .archive_file(&name, &archive, form)
            .await
            .map_err(Refusal::into_error)
    }
}

pub(crate) struct NodeMutation;

#[Object]
impl NodeMutation {
    /// Add and start ledger `name`, its folder made in `ledgersDir` with
    /// `settings` as its `ledger.json` (none: `{}`, a ledger of its own with
    /// no mesh) — or, with `newMeshPorts` (`FROM-TO`), in a mesh of its own
    /// on a free UDP port in that range. `label`: the company's display
    /// label (011 unit 2), its first label record, by the rule of `setLabel`
    /// — refused, `INVALID_INPUT`, before anything is made.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn add_ledger(
        &self,
        context: &Context<'_>,
        name: String,
        settings: Option<String>,
        new_mesh_ports: Option<String>,
        label: Option<String>,
    ) -> async_graphql::Result<LedgerInformation> {
        admin(context)
            .add(
                &name,
                settings.as_deref(),
                new_mesh_ports.as_deref(),
                label.as_deref(),
            )
            .await
            .map_err(Refusal::into_error)
    }

    /// Stop ledger `name` and move its folder to `ledgersDir/.removed/`.
    /// Refused while it holds bank connections (`BANKS_CONNECTED`):
    /// disconnect them first. The refusal names them in `extensions.banks`,
    /// or says `extensions.plaidOff: true` when no Plaid service runs for it
    /// on this server (Plaid off for it, or the company not served), where
    /// they can't be read (024).
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn remove_ledger(
        &self,
        context: &Context<'_>,
        name: String,
    ) -> async_graphql::Result<RemovedLedger> {
        admin(context)
            .remove(&name)
            .await
            .map_err(Refusal::into_error)
    }

    /// Start company `name`'s books over (015): its books — the `.bean`, the
    /// bank inbox, its node id and mesh — archived in its folder's
    /// `archives/`, and the company started on empty books in a mesh of its
    /// own, with a new node id. It keeps its people, each key still working,
    /// its label, its fiscal year start and its other settings; its other
    /// servers stay on the archived books until the company is removed there
    /// and they are invited again. `confirmName` must be the company's name
    /// (`NAME_MISMATCH`). An option that removes
    /// this server's bank connections, at Plaid for good, needs `removeBanks:
    /// true` too (`BANKS_CONNECTED` without it, listing them in its message
    /// and in `extensions.banks`); `FETCH_AGAIN` keeps them. With Plaid off
    /// for the company on this server, a company with bank connections is
    /// refused `BANKS_CONNECTED` with `extensions.plaidOff: true`, whatever
    /// `removeBanks` says (024). Refused, with nothing changed, for `default`
    /// (`INVALID_INPUT`) and a company not served (`NO_SUCH_LEDGER`); a bank
    /// Plaid won't remove stops it before the books move
    /// (`BANK_REMOVE_FAILED`, naming those removed already).
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn start_ledger_over(
        &self,
        context: &Context<'_>,
        name: String,
        keep: StartOverKeep,
        confirm_name: String,
        #[graphql(default)] remove_banks: bool,
    ) -> async_graphql::Result<StartedOver> {
        admin(context)
            .start_over(&name, keep, &confirm_name, remove_banks)
            .await
            .map_err(|refusal| logged("a start-over", &name, refusal).into_error())
    }

    /// Put company `name`'s archive `archive` back (015 unit 2): its current
    /// books archived (`restore`), the archive's books, node id and mesh
    /// current again, and the company's people as they are now — anyone
    /// added or changed since written, anyone gone since revoked — with its
    /// label and fiscal year start. The company's bank connections stay as
    /// they are (unit 4): each one the archive had gets its mappings back,
    /// and each fetches again from the start at its next sync. `confirmName`
    /// must be the company's name (`NAME_MISMATCH`). Refused, with nothing
    /// changed, as `startLedgerOver` is, and with `NO_SUCH_ARCHIVE`,
    /// `LEDGER_CONFLICT` (another company has its mesh or node id) or
    /// `NOT_AN_ADMIN_NODE` (its `auth.adminNodes` leave this server out).
    /// With Plaid off for the company on this server, a company with bank
    /// connections is refused `BANKS_CONNECTED` with `extensions.plaidOff:
    /// true` (024).
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn restore_ledger_archive(
        &self,
        context: &Context<'_>,
        name: String,
        archive: String,
        confirm_name: String,
    ) -> async_graphql::Result<RestoredArchive> {
        admin(context)
            .restore(&name, &archive, &confirm_name)
            .await
            .map_err(|refusal| logged("a restore", &name, refusal).into_error())
    }

    /// Delete company `name`'s archive `archive` for good (015 unit 2), and
    /// answer it as it was listed. `confirmName` must be the company's name
    /// (`NAME_MISMATCH`). Refused with `NO_SUCH_ARCHIVE`, and with
    /// `START_OVER_UNDER_WAY` while a start-over or restore is unfinished.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn delete_ledger_archive(
        &self,
        context: &Context<'_>,
        name: String,
        archive: String,
        confirm_name: String,
    ) -> async_graphql::Result<LedgerArchive> {
        admin(context)
            .delete_archive(&name, &archive, &confirm_name)
            .await
            .map_err(|refusal| logged("an archive's delete", &name, refusal).into_error())
    }

    /// Stop ledger `name` and start it again from its `ledger.json`.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn restart_ledger(
        &self,
        context: &Context<'_>,
        name: String,
    ) -> async_graphql::Result<LedgerInformation> {
        admin(context)
            .restart(&name)
            .await
            .map_err(Refusal::into_error)
    }

    /// An invitation to company `name`'s mesh, for a second server: one line
    /// with its mesh and this node's id, `address` the host other servers
    /// reach this one by (its domain, or its IP address).
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn invite_ledger(
        &self,
        context: &Context<'_>,
        name: String,
        address: String,
    ) -> async_graphql::Result<String> {
        admin(context)
            .invite(&name, &address)
            .await
            .map_err(Refusal::into_error)
    }

    /// Join the company an invitation invites to: added here in its mesh on
    /// a free UDP port of `newMeshPorts` (`FROM-TO`), the inviting server its
    /// peer; `address` is this server's. The reply goes back to the inviting
    /// server, for `acceptLedger`.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn join_ledger(
        &self,
        context: &Context<'_>,
        invitation: String,
        address: String,
        new_mesh_ports: String,
    ) -> async_graphql::Result<JoinedLedger> {
        admin(context)
            .join(&invitation, &address, &new_mesh_ports)
            .await
            .map(|(ledger, reply, trusts)| JoinedLedger {
                ledger,
                reply,
                trusts,
            })
            .map_err(Refusal::into_error)
    }

    /// Accept a reply to this node's invitation: the replying server joins
    /// the company's peers here, and the company restarts with it.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn accept_ledger(
        &self,
        context: &Context<'_>,
        reply: String,
    ) -> async_graphql::Result<AcceptedLedger> {
        admin(context)
            .accept(&reply)
            .await
            .map(|(ledger, reply)| AcceptedLedger {
                ledger,
                node_identifier: reply.node_identifier,
                address: reply.address,
            })
            .map_err(Refusal::into_error)
    }

    /// Name company `name`'s peer `nodeId` on this server, and say where its
    /// API is served (`https://host[:port]`), for `meshPeers` on the company's
    /// endpoint. The two replace what was there: one left out is cleared. No
    /// restart, and the other servers keep their own.
    #[graphql(complexity = "CHANGE_COMPLEXITY")]
    async fn set_peer_details(
        &self,
        context: &Context<'_>,
        name: String,
        #[graphql(name = "nodeId")] node_identifier: String,
        peer_name: Option<String>,
        web_address: Option<String>,
    ) -> async_graphql::Result<PeerDetailsSet> {
        let details =
            crate::mesh_peers::PeerDetails::checked(peer_name.as_deref(), web_address.as_deref());
        admin(context)
            .set_peer_details(&name, &node_identifier, details)
            .await
            .map_err(Refusal::into_error)
    }
}

/// The node endpoint's schema, over `admin`.
pub(crate) fn node_schema(admin: Arc<NodeAdmin>, introspection: bool) -> NodeSchema {
    node_schema_builder(introspection).data(admin).finish()
}

/// The node endpoint's schema before its data: what `node_schema` serves, and
/// what `docs/api/node-schema.graphql` publishes (011).
pub(crate) fn node_schema_builder(
    introspection: bool,
) -> async_graphql::SchemaBuilder<NodeQuery, NodeMutation, EmptySubscription> {
    let builder = Schema::build(NodeQuery, NodeMutation, EmptySubscription)
        .limit_depth(crate::graphql::GRAPHQL_MAXIMUM_DEPTH)
        .limit_complexity(NODE_MAXIMUM_COMPLEXITY)
        .extension(crate::graphql::request_shape::RequestShape)
        .extension(crate::request_log::LogFields);
    if introspection {
        builder
    } else {
        builder.disable_introspection()
    }
}

/// `/node/graphql`: run the request on a task of its own, which a request cut
/// short does not stop (a ledger is never left half added or half stopped).
pub(crate) async fn node_graphql(
    State(schema): State<NodeSchema>,
    request: GraphQLRequest,
) -> Response {
    let request = request.into_inner();
    let operation_name = request.operation_name.clone();
    let fields = RootFields::new(operation_name.as_deref());
    let request = request.data(fields.clone());
    let response = match crate::spawn_detached_in_span(async move { schema.execute(request).await })
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => async_graphql::Response::from_errors(vec![async_graphql::ServerError::new(
            format!("the request did not finish: {error}"),
            None,
        )]),
    };
    // 009: behind `operator_only`, so the operator's: its line says so.
    let errors = response.errors.len();
    let response = GraphQLResponse::from(response).into_response();
    RequestNote::new(
        Some(&crate::access_control::Caller::operator()),
        operation_name.as_deref(),
        errors,
    )
    .with_fields(&fields)
    .attach(response)
}

/// The operator key, or 401 — exactly a wrong key's answer anywhere else. A
/// person's key, from any ledger's access list, is refused.
pub(crate) async fn operator_only(
    State(ledgers): State<Ledgers>,
    request: Request,
    next: Next,
) -> Response {
    if ledgers.is_operator(request.headers()).await {
        // 011 unit 20: the request line names the operator even when the
        // answer is not the handler's (the timeout's 504, a hang-up).
        crate::request_log::CallerSlot::fill(&request, &crate::access_control::Caller::operator());
        next.run(request).await
    } else {
        crate::auth::unauthorized()
    }
}

/// The node endpoint's budget (011 unit 2c): its own table, beside the
/// ledgers'.
#[derive(Clone)]
pub(crate) struct NodeLimit {
    pub(crate) ledgers: Ledgers,
    pub(crate) limiter: crate::rate_limit::RateLimiter,
}

/// `/node/graphql`'s rate limit, before [`operator_only`] (011 unit 2c): the
/// operator key is charged by who it is (`http.rateLimit.perKey`), whatever
/// address it comes from; anyone else (no key, a person's key, a wrong one)
/// per address (`perAddress`), before its `401`. With auth off there is no key
/// to tell callers apart by, so every caller is charged per address.
pub(crate) async fn node_rate_limit(
    State(limit): State<NodeLimit>,
    request: Request,
    next: Next,
) -> Response {
    let allowed = if limit.ledgers.is_operator_key(request.headers()).await {
        limit
            .limiter
            .allow_caller(crate::rate_limit::OPERATOR_IDENTITY)
    } else {
        limit
            .limiter
            .allow_request(crate::rate_limit::peer_of(&request), request.headers())
    };
    if allowed {
        next.run(request).await
    } else {
        crate::rate_limit::too_many_requests()
    }
}

/// A node with the node endpoint, for tests here and in `ledger_cli`.
#[cfg(test)]
pub(crate) mod test_node {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::Arc;

    use axum::Router;
    use tower_http::cors::CorsLayer;

    use super::{node_schema, NodeAdmin};
    use crate::config::LedgerConfiguration;
    use crate::ledger_runtime::{self, NodeIdentifiers, NodeSettings};
    use crate::ledgers::Ledgers;
    use crate::rate_limit::RateLimiter;
    use crate::request_guard::RequestGuardState;

    pub(crate) const OPERATOR: &str = "operator-key-for-the-node-endpoint-tests-0123456789";

    pub(crate) struct Node {
        pub directory: tempfile::TempDir,
        pub application: Router,
        pub admin: Arc<NodeAdmin>,
        pub ledgers: Ledgers,
    }

    impl Node {
        pub(crate) fn ledgers_directory(&self) -> std::path::PathBuf {
            self.directory.path().join("ledgers")
        }
    }

    /// The config file's ledger at `path`, as a node with only `ledgerPath`
    /// set has it.
    fn ledger_at(path: &Path) -> LedgerConfiguration {
        let file = tempfile::NamedTempFile::new().expect("config file");
        std::fs::write(file.path(), r#"{ "ledgerPath": "./data/ledger.bean" }"#).expect("write");
        let mut configuration =
            crate::config::NodeConfiguration::load_from_path(&file.path().to_path_buf())
                .expect("config")
                .ledger_configuration();
        configuration.ledger_path = path.to_string_lossy().into_owned();
        configuration
    }

    /// A node serving its config file's ledger, with an empty `ledgersDir`
    /// and the node endpoint.
    pub(crate) async fn node() -> Node {
        node_with(Arc::default()).await
    }

    /// [`node`], its ledgers started with `plaid` (007).
    pub(crate) async fn node_with(plaid: Arc<crate::plaid::PlaidNodeEnvironment>) -> Node {
        // Under the working directory, where a ledger's paths must resolve.
        let directory = tempfile::Builder::new()
            .prefix(".test-ledgers-")
            .tempdir_in(".")
            .expect("temp dir");
        let settings = NodeSettings {
            authentication_enabled: true,
            operator_key: OPERATOR.to_owned(),
            graphiql: false,
            health_shows_version: false,
            node_identifiers: NodeIdentifiers::default(),
            plaid,
        };
        let ledgers = Ledgers::new(true, OPERATOR.to_owned(), 64, RateLimiter::graphql());
        let default = ledger_runtime::start(
            "default",
            &ledger_at(&directory.path().join("default.bean")),
            &settings,
        )
        .await
        .expect("the default ledger starts");
        assert!(ledgers
            .insert_running("default", default, false)
            .await
            .is_ok());
        let admin = Arc::new(NodeAdmin::new(
            ledgers.clone(),
            directory.path().join("ledgers"),
            settings,
            crate::config::MAXIMUM_LEDGERS,
        ));
        let application = crate::build_application_with_limiter(
            ledgers.clone(),
            RequestGuardState {
                allowed_hosts: Arc::new(["127.0.0.1".to_owned()].into()),
                allowed_origins: Arc::new(HashSet::new()),
                tls_terminated: false,
            },
            CorsLayer::new(),
            false,
            RateLimiter::graphql(),
            Some(node_schema(Arc::clone(&admin), false)),
            crate::http_server::HttpServerSettings::default().request_timeout,
        );
        Node {
            directory,
            application,
            admin,
            ledgers,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::Router;
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use std::sync::Arc;

    use super::test_node::{node, node_with, Node, OPERATOR};
    use crate::config::{ledger_folders, LedgerConfiguration};

    async fn post(
        application: &Router,
        path: &str,
        key: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "127.0.0.1")
            .header("content-type", "application/json");
        if let Some(key) = key {
            request = request.header("x-api-key", key);
        }
        let response = application
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).expect("request"))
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

    /// `query` on the node endpoint with the operator key.
    async fn node_query(application: &Router, query: &str, variables: Value) -> Value {
        let (status, body) = post(
            application,
            "/node/graphql",
            Some(OPERATOR),
            json!({ "query": query, "variables": variables }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn add(application: &Router, name: &str, settings: Option<&str>) -> Value {
        node_query(
            application,
            "mutation($name: String!, $settings: String) { addLedger(name: $name, settings: $settings) { name served reason nodeId } }",
            json!({ "name": name, "settings": settings }),
        )
        .await
    }

    async fn remove(application: &Router, name: &str) -> Value {
        node_query(
            application,
            "mutation($name: String!) { removeLedger(name: $name) { name movedTo } }",
            json!({ "name": name }),
        )
        .await
    }

    async fn restart(application: &Router, name: &str) -> Value {
        node_query(
            application,
            "mutation($name: String!) { restartLedger(name: $name) { name served reason nodeId } }",
            json!({ "name": name }),
        )
        .await
    }

    fn code(body: &Value) -> Option<&str> {
        body["errors"][0]["extensions"]["code"].as_str()
    }

    /// A refusal's `extensions.banks` and `extensions.plaidOff` (024).
    fn banks_extensions(body: &Value) -> (&Value, &Value) {
        let extensions = &body["errors"][0]["extensions"];
        (&extensions["banks"], &extensions["plaidOff"])
    }

    async fn open_account(application: &Router, path: &str, account: &str) -> (StatusCode, Value) {
        post(
            application,
            path,
            Some(OPERATOR),
            json!({ "query": format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#) }),
        )
        .await
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    }

    /// 011 unit 2: a label given to `addLedger` is the company's first label
    /// record — answered, listed by `ledgers`, shown by the company's own
    /// `me` (which names the company by its path), and kept across a
    /// restart. A label refused is refused before anything is made: no
    /// company, no folder.
    ///
    /// Bug-catch: take `label` and never write it, and a company created
    /// with a business name shows none; check it only after the company is
    /// made, and a refused label leaves a company the UI never saw created.
    #[tokio::test]
    async fn a_label_given_to_add_ledger_is_written_listed_and_kept() {
        const ADD: &str = "mutation($name: String!, $label: String) { addLedger(name: $name, label: $label) { name served label } }";
        let node = node().await;
        let added = node_query(
            &node.application,
            ADD,
            json!({ "name": "acme", "label": " Acme Plumbing LLC " }),
        )
        .await;
        assert_eq!(
            added["data"]["addLedger"],
            json!({ "name": "acme", "served": true, "label": "Acme Plumbing LLC" }),
            "{added}"
        );
        let (status, me) = post(
            &node.application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            json!({ "query": "{ me { ledger label role } }" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{me}");
        assert_eq!(
            me["data"]["me"],
            json!({ "ledger": "acme", "label": "Acme Plumbing LLC", "role": "OPERATOR" }),
            "{me}"
        );
        let unlabelled = add(&node.application, "beta", None).await;
        assert!(unlabelled["errors"].is_null(), "{unlabelled}");
        let listed = node_query(&node.application, "{ ledgers { name label } }", json!({})).await;
        assert_eq!(
            listed["data"]["ledgers"],
            json!([
                { "name": "acme", "label": "Acme Plumbing LLC" },
                { "name": "beta", "label": null },
                { "name": "default", "label": null },
            ]),
            "{listed}"
        );
        let restarted = node_query(
            &node.application,
            "mutation { restartLedger(name: \"acme\") { label } }",
            json!({}),
        )
        .await;
        assert_eq!(
            restarted["data"]["restartLedger"]["label"], "Acme Plumbing LLC",
            "{restarted}"
        );

        let refused = node_query(
            &node.application,
            ADD,
            json!({ "name": "gamma", "label": "Gamma\u{202E}" }),
        )
        .await;
        assert_eq!(code(&refused), Some("INVALID_INPUT"), "{refused}");
        assert!(!node.ledgers_directory().join("gamma").exists());
        assert!(!node.ledgers.holds("gamma").await);
        node.admin.stop_all().await;
    }

    /// 003 step 4: a ledger added while the node runs is served at once at
    /// `/ledgers/<name>/graphql`, its folder is in place for the next boot —
    /// folder 0700, `ledger.json` 0600, nothing left under a temporary name —
    /// and a ledger that signs gets its node key made with it.
    ///
    /// Bug-catch: start the ledger without serving it and its requests get
    /// 404; leave the folder under its temporary name and the next boot does
    /// not serve it; make no key and a ledger that signs cannot start.
    #[tokio::test]
    async fn an_added_ledger_is_served_at_once_and_kept_for_the_next_boot() {
        let node = node().await;
        let added = add(&node.application, "acme", None).await;
        assert_eq!(
            added["data"]["addLedger"],
            json!({ "name": "acme", "served": true, "reason": null, "nodeId": null }),
            "{added}"
        );
        let (status, body) =
            open_account(&node.application, "/ledgers/acme/graphql", "Assets:Bank").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["errors"].is_null(), "{body}");

        let folder = node.ledgers_directory().join("acme");
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&folder.join("ledger.json")), 0o600);
        let names: Vec<String> = std::fs::read_dir(node.ledgers_directory())
            .expect("ledgersDir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, ["acme"], "nothing left under a temporary name");
        let folders = ledger_folders(&node.ledgers_directory()).expect("folders");
        assert_eq!(folders.len(), 1);
        assert!(LedgerConfiguration::load_folder(&folder).is_ok());

        let signing = r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "beta-books" } }"#;
        let added = add(&node.application, "beta", Some(signing)).await;
        assert_eq!(added["data"]["addLedger"]["served"], true, "{added}");
        let node_identifier = added["data"]["addLedger"]["nodeId"]
            .as_str()
            .unwrap_or_else(|| panic!("a node id: {added}"))
            .to_owned();
        assert!(node.ledgers_directory().join("beta/iroh.secret").is_file());

        let listed = node_query(
            &node.application,
            "{ ledgers { name served nodeId } }",
            json!({}),
        )
        .await;
        assert_eq!(
            listed["data"]["ledgers"],
            json!([
                { "name": "acme", "served": true, "nodeId": null },
                { "name": "beta", "served": true, "nodeId": node_identifier },
                { "name": "default", "served": true, "nodeId": null },
            ]),
            "{listed}"
        );
        node.admin.stop_all().await;
    }

    /// 007: a ledger whose folder holds bank connections is not removed (its
    /// items would stay live at Plaid with nothing to remove them); once they
    /// are gone it is. With no Plaid service for it here the refusal says
    /// `plaidOff` (024).
    ///
    /// Bug-catch: without the guard, removing the company moves the tokens
    /// aside and strands every connected bank at Plaid; SO-R60 (`plaidOff`
    /// left out of the removal's refusal).
    #[tokio::test]
    async fn a_ledger_with_connected_banks_is_not_removed() {
        use crate::secret_store::{Secret, SecretStore, StoreKey};
        let node = node().await;
        let added = add(&node.application, "acme", None).await;
        assert!(added["errors"].is_null(), "{added}");
        let folder = node.ledgers_directory().join("acme");
        let key = StoreKey::generate();
        let mut store = SecretStore::open(&folder, "acme", &key).unwrap();
        store
            .put("plaid/items/item1/access_token", &Secret::new("access-x"))
            .unwrap();

        let refused = remove(&node.application, "acme").await;
        assert_eq!(code(&refused), Some("BANKS_CONNECTED"), "{refused}");
        assert_eq!(
            banks_extensions(&refused),
            (&Value::Null, &json!(true)),
            "no Plaid service here: plaidOff: {refused}"
        );
        assert!(folder.join("ledger.json").exists());

        store.remove("plaid/items/item1/access_token").unwrap();
        let removed = remove(&node.application, "acme").await;
        assert!(
            removed["data"]["removeLedger"]["movedTo"].is_string(),
            "{removed}"
        );
    }

    const START_OVER: &str = "mutation($name: String!, $confirm: String!) { startLedgerOver(name: $name, keep: CLEAN_SLATE, confirmName: $confirm) { ledger { name served nodeId label } archive { id kind nodeId meshId } people } }";

    /// `query` on company `name`'s endpoint with `key`.
    async fn company_query(node: &Node, name: &str, key: &str, query: &str) -> (StatusCode, Value) {
        post(
            &node.application,
            &format!("/ledgers/{name}/graphql"),
            Some(key),
            json!({ "query": query }),
        )
        .await
    }

    /// Company `acme`, signing, with a label, a fiscal year start, an account,
    /// Ana (write) and Bo (revoked): its node id and Ana's (user id, key).
    async fn acme_with_people(node: &Node) -> (String, (String, String), String) {
        acme_with_people_and(
            node,
            r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "acme-books" } }"#,
        )
        .await
    }

    /// [`acme_with_people`], its `ledger.json` `settings`.
    async fn acme_with_people_and(
        node: &Node,
        settings: &str,
    ) -> (String, (String, String), String) {
        let added = node_query(
            &node.application,
            "mutation($settings: String) { addLedger(name: \"acme\", settings: $settings, label: \"Acme\") { nodeId } }",
            json!({ "settings": settings }),
        )
        .await;
        let node_identifier = added["data"]["addLedger"]["nodeId"]
            .as_str()
            .unwrap_or_else(|| panic!("a node id: {added}"))
            .to_owned();
        let grant = |name: &'static str| async move {
            let (status, body) = company_query(
                node,
                "acme",
                OPERATOR,
                &format!(
                    r#"mutation {{ grantAccess(name: "{name}", role: WRITE) {{ userId key }} }}"#
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let granted = &body["data"]["grantAccess"];
            (
                granted["userId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{body}"))
                    .to_owned(),
                granted["key"].as_str().expect("key").to_owned(),
            )
        };
        let ana = grant("Ana").await;
        let (bo, bo_key) = grant("Bo").await;
        for change in [
            format!(r#"mutation {{ revokeAccess(userId: "{bo}") }}"#),
            r#"mutation { setFiscalYearStart(start: "04-01") }"#.to_owned(),
            r#"mutation { openAccount(name: "Assets:Bank", date: "2026-01-01") }"#.to_owned(),
        ] {
            let (_, body) = company_query(node, "acme", OPERATOR, &change).await;
            assert!(body["errors"].is_null(), "{change}: {body}");
        }
        (node_identifier, ana, bo_key)
    }

    /// What Ana sees of the company with her key: her user id, the label, the
    /// fiscal year start, and the accounts.
    async fn as_ana(node: &Node, key: &str) -> (StatusCode, Value) {
        company_query(
            node,
            "acme",
            key,
            "{ me { userId label fiscalYearStart } accounts { name } }",
        )
        .await
    }

    /// 015 unit 1: a company started over is served at once on empty books —
    /// no accounts — in a mesh of its own with a new node id, and keeps its
    /// label, its fiscal year start and its people: Ana's key works, with her
    /// user id, and Bo, revoked, stays out. Its books — the `.bean` with the
    /// account, the node key and the old settings — are an archive in its
    /// folder that `ledgerArchives` lists; after a restart nothing changes.
    ///
    /// Bug-catch: SO-R1 (the people not written again) and SO-R2 (a new key
    /// minted for them) lock every person out of the new books; SO-R4 (the
    /// node key kept) ties the new mesh to the old one by one node id; SO-R8
    /// (no new key made) leaves a company that signs without one, not served.
    #[tokio::test]
    async fn a_company_started_over_keeps_its_people_on_empty_books_in_a_mesh_of_its_own() {
        let node = node().await;
        let (old_node, (ana, ana_key), bo_key) = acme_with_people(&node).await;
        let (_, before) = as_ana(&node, &ana_key).await;
        assert_eq!(
            before["data"]["accounts"],
            json!([{ "name": "Assets:Bank" }]),
            "{before}"
        );

        let started = node_query(
            &node.application,
            START_OVER,
            json!({ "name": "acme", "confirm": "acme" }),
        )
        .await;
        let answer = &started["data"]["startLedgerOver"];
        assert_eq!(answer["ledger"]["served"], true, "{started}");
        assert_eq!(answer["ledger"]["label"], "Acme", "{started}");
        assert_eq!(answer["people"], 1, "{started}");
        let new_node = answer["ledger"]["nodeId"].as_str().expect("a node id");
        assert_ne!(new_node, old_node, "a new identity");
        let archive = answer["archive"]["id"]
            .as_str()
            .expect("an archive")
            .to_owned();
        assert!(archive.ends_with("-clean-slate"), "{archive}");
        assert_eq!(
            answer["archive"],
            json!({ "id": archive, "kind": "clean-slate", "nodeId": old_node, "meshId": "acme-books" })
        );

        let (status, after) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK, "{after}");
        assert_eq!(
            after["data"],
            json!({
                "me": { "userId": ana, "label": "Acme", "fiscalYearStart": "04-01" },
                "accounts": [],
            }),
            "{after}"
        );
        let (status, _) = as_ana(&node, &bo_key).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "Bo stays revoked");

        let folder = node.ledgers_directory().join("acme");
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(folder.join("ledger.json")).expect("settings"),
        )
        .expect("JSON");
        assert_ne!(settings["p2p"]["meshId"], "acme-books");
        let archived = folder.join("archives").join(&archive);
        assert_eq!(mode(&archived), 0o700);
        assert!(std::fs::read_to_string(archived.join("ledger.bean"))
            .expect("the old books")
            .contains("Assets:Bank"));
        assert!(archived.join("iroh.secret").is_file());
        assert!(std::fs::read_to_string(archived.join("ledger.json"))
            .expect("the old settings")
            .contains("acme-books"));
        assert!(!folder.join(crate::start_over::MARKER_FILE).exists());
        let listed = node_query(
            &node.application,
            "{ ledgerArchives(name: \"acme\") { id kind } }",
            json!({}),
        )
        .await;
        assert_eq!(
            listed["data"]["ledgerArchives"],
            json!([{ "id": archive, "kind": "clean-slate" }]),
            "{listed}"
        );

        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["nodeId"], new_node,
            "{restarted}"
        );
        let (status, again) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["data"], after["data"], "{again}");
        let (_, people) = company_query(&node, "acme", OPERATOR, "{ accessList { userId } }").await;
        assert_eq!(
            people["data"]["accessList"],
            json!([{ "userId": ana }]),
            "{people}"
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 5: a start-over, a restore or an archive's delete that is
    /// refused is in the node's log, with the code and why: the request may
    /// have timed out before the answer. A name sent with a line break can't
    /// start a line there.
    ///
    /// Bug-catch: SO-R56 (the refusals not logged): a start-over whose bank
    /// Plaid won't remove, after its request timed out, leaves no trace.
    #[tokio::test]
    async fn a_refused_start_over_or_restore_is_in_the_nodes_log() {
        let node = node().await;
        let (_, logged) = crate::test_support::capture_logs("warn", async {
            for mutation in [
                "startLedgerOver(name: \"acme\", keep: CLEAN_SLATE, confirmName: \"amce\") { people }",
                "restoreLedgerArchive(name: \"acme\", archive: \"OLD\", confirmName: \"amce\") { people }",
                "deleteLedgerArchive(name: \"acme\\nforged\", archive: \"OLD\", confirmName: \"x\") { id }",
            ] {
                let answer = node_query(
                    &node.application,
                    &format!("mutation {{ {mutation} }}"),
                    json!({}),
                )
                .await;
                assert!(answer["errors"][0].is_object(), "{answer}");
            }
        })
        .await;
        let lines: Vec<&str> = logged
            .lines()
            .filter(|line| line.contains(" refused: "))
            .collect();
        assert_eq!(lines.len(), 3, "{logged}");
        for (line, change) in lines
            .iter()
            .zip(["a start-over", "a restore", "an archive's delete"])
        {
            assert!(line.contains(&format!("{change} refused: ")), "{line}");
        }
        assert!(lines[0].contains("NAME_MISMATCH"), "{logged}");
        assert!(!logged.lines().any(|line| line.starts_with("forged")));
        node.admin.stop_all().await;
    }

    /// 015 unit 1: a start-over the node refuses changes nothing: the config
    /// file's company, a name typed wrong, a company it doesn't serve, and
    /// one holding bank connections with Plaid off for it here (unit 4: they
    /// can be neither removed nor kept), saying `plaidOff` (024).
    ///
    /// Bug-catch: SO-R58 (`plaidOff` left out, so a reader can't tell this
    /// refusal from the one `removeBanks: true` gets past); SO-R6
    /// (`confirmName` not checked): one wrong name in a request starts a
    /// company over; SO-R12 (a linked `ledger.bean` taken): the archive
    /// holds a link, and the file it names stays in use.
    #[tokio::test]
    async fn a_start_over_the_node_refuses_changes_nothing() {
        use crate::secret_store::{Secret, SecretStore, StoreKey};
        let node = node().await;
        let (_, (_, ana_key), _) = acme_with_people(&node).await;
        let folder = node.ledgers_directory().join("acme");
        let key = StoreKey::generate();
        let mut store = SecretStore::open(&folder, "acme", &key).expect("store");
        store
            .put("plaid/items/item1/access_token", &Secret::new("access-x"))
            .expect("a connection");
        for (name, confirm, expected) in [
            ("default", "default", "INVALID_INPUT"),
            ("acme", "acme-typo", "NAME_MISMATCH"),
            ("nobody", "nobody", "NO_SUCH_LEDGER"),
            ("acme", "acme", "BANKS_CONNECTED"),
        ] {
            let refused = node_query(
                &node.application,
                START_OVER,
                json!({ "name": name, "confirm": confirm }),
            )
            .await;
            assert_eq!(code(&refused), Some(expected), "{name}: {refused}");
            if expected == "BANKS_CONNECTED" {
                assert_eq!(
                    banks_extensions(&refused),
                    (&Value::Null, &json!(true)),
                    "Plaid off: no names, and plaidOff: {refused}"
                );
            }
        }

        // A `ledger.bean` that is a link (T82): the archive would hold the
        // link, and the file it names would stay in use.
        if let Some(crate::ledgers::Taken::Running(Some(running))) = node.ledgers.take("acme").await
        {
            super::stop("acme", *running).await;
        }
        let named = node.ledgers_directory().join("acme-books.bean");
        std::fs::rename(folder.join("ledger.bean"), &named).expect("the books moved");
        std::os::unix::fs::symlink(&named, folder.join("ledger.bean")).expect("a link");
        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        let refused = node_query(
            &node.application,
            START_OVER,
            json!({ "name": "acme", "confirm": "acme" }),
        )
        .await;
        assert_eq!(code(&refused), Some("INVALID_INPUT"), "{refused}");
        assert!(folder.join("ledger.bean").is_symlink(), "the link stays");
        assert!(!folder.join("archives").exists());
        let (status, still) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            still["data"]["accounts"],
            json!([{ "name": "Assets:Bank" }]),
            "{still}"
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 1: a start-over stopped before it moved anything — the node
    /// went down — is finished by the company's next start: the books
    /// archived, the new books given its people.
    ///
    /// Bug-catch: SO-R7 (a restart that doesn't finish it): the company
    /// starts with no one able to sign in, or on its old books with the new
    /// mesh's marker still waiting.
    #[tokio::test]
    async fn a_start_over_cut_short_is_finished_by_a_restart() {
        let node = node().await;
        let (_, (ana, ana_key), _) = acme_with_people(&node).await;
        let folder = node.ledgers_directory().join("acme");
        let (books, _, node_identifier) = node.ledgers.books_of("acme").await.expect("served");
        let kept = crate::start_over::read_kept(&*books.read().await, None);
        drop(books);
        if let Some(crate::ledgers::Taken::Running(Some(running))) = node.ledgers.take("acme").await
        {
            super::stop("acme", *running).await;
        }
        let settings = crate::start_over::new_books_settings(
            &std::fs::read_to_string(folder.join("ledger.json")).expect("settings"),
        )
        .expect("new settings");
        crate::start_over::begin_cut_short(
            &folder,
            "20261213T100000Z-clean-slate",
            crate::start_over::ArchiveInformation {
                kind: "clean-slate".to_owned(),
                at: "2026-12-13T10:00:00Z".to_owned(),
                node_identifier,
                mesh_identifier: Some("acme-books".to_owned()),
                ..crate::start_over::ArchiveInformation::default()
            },
            settings,
            kept,
        )
        .expect("cut short");

        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        let (status, after) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK, "{after}");
        assert_eq!(after["data"]["me"]["userId"], ana);
        assert_eq!(after["data"]["accounts"], json!([]), "{after}");
        assert!(folder
            .join("archives/20261213T100000Z-clean-slate/ledger.bean")
            .is_file());
        assert!(!folder.join(crate::start_over::MARKER_FILE).exists());
        node.admin.stop_all().await;
    }

    /// 015 unit 1: a start-over stopped after its records were committed and
    /// before its marker went is finished by the next start without writing
    /// anyone, or the label or fiscal year start, a second time.
    ///
    /// Bug-catch: SO-R10 (what the books hold not looked at): each crash in
    /// that window adds a grant per person, a label and a fiscal year start.
    #[tokio::test]
    async fn a_start_over_finished_twice_writes_nothing_twice() {
        let node = node().await;
        let (_, (ana, ana_key), _) = acme_with_people(&node).await;
        let started = node_query(
            &node.application,
            START_OVER,
            json!({ "name": "acme", "confirm": "acme" }),
        )
        .await;
        assert_eq!(started["data"]["startLedgerOver"]["people"], 1, "{started}");
        let folder = node.ledgers_directory().join("acme");
        let (books, _, _) = node.ledgers.books_of("acme").await.expect("served");
        let kept = crate::start_over::read_kept(&*books.read().await, None);
        drop(books);
        let records = || {
            let books = std::fs::read_to_string(folder.join("ledger.bean")).expect("books");
            [
                "\"openledger-access\" \"grant\"",
                "\"openledger-label\"",
                "\"openledger-fiscal-year\"",
            ]
            .map(|record| books.matches(record).count())
        };
        assert_eq!(records(), [1, 1, 1]);

        crate::start_over::begin_writing_again(&folder, kept).expect("the marker back");
        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert!(!folder.join(crate::start_over::MARKER_FILE).exists());
        assert_eq!(records(), [1, 1, 1], "nothing written twice");
        let (status, after) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK, "{after}");
        assert_eq!(after["data"]["me"]["userId"], ana);
        node.admin.stop_all().await;
    }

    const RESTORE: &str = "mutation($name: String!, $archive: String!, $confirm: String!) { restoreLedgerArchive(name: $name, archive: $archive, confirmName: $confirm) { ledger { name served nodeId label } restored { id kind } archive { id kind nodeId accounts people } people } }";
    const ARCHIVES: &str = "query($name: String!) { ledgerArchives(name: $name) { id kind by entries accounts people bytes } }";
    const ARCHIVE_FILE: &str = "query($name: String!, $archive: String!, $form: ArchiveFileForm!) { ledgerArchiveFile(name: $name, archive: $archive, form: $form) }";
    const DELETE_ARCHIVE: &str = "mutation($name: String!, $archive: String!, $confirm: String!) { deleteLedgerArchive(name: $name, archive: $archive, confirmName: $confirm) { id people } }";

    /// Start `acme` over: its archive's id, and its new node id.
    async fn start_acme_over(node: &Node) -> (String, String) {
        let started = node_query(
            &node.application,
            START_OVER,
            json!({ "name": "acme", "confirm": "acme" }),
        )
        .await;
        let answer = &started["data"]["startLedgerOver"];
        (
            answer["archive"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{started}"))
                .to_owned(),
            answer["ledger"]["nodeId"]
                .as_str()
                .expect("a node id")
                .to_owned(),
        )
    }

    /// The ids `ledgerArchives` lists for `acme`.
    async fn archive_identifiers(node: &Node) -> Vec<String> {
        let listed = node_query(&node.application, ARCHIVES, json!({ "name": "acme" })).await;
        listed["data"]["ledgerArchives"]
            .as_array()
            .unwrap_or_else(|| panic!("{listed}"))
            .iter()
            .map(|archive| archive["id"].as_str().expect("an id").to_owned())
            .collect()
    }

    /// 015 unit 2: an archive put back is the company's books again — its
    /// account, its node id, its mesh — with the company's people as they
    /// are now: Cy, added after the start-over, signs in with his user id;
    /// Ana, revoked after it, and Bo, revoked before, stay out; the label
    /// set since is kept. The books it replaced are an archive of kind
    /// `restore`, and the archive put back is no longer listed. After a
    /// restart nothing changes, and the books replaced can be put back in
    /// turn. The books closed before the start-over (023) are open after
    /// it, and closed again, on the same date, once put back.
    ///
    /// Bug-catch: SO-R13 (no revoke on a restore) lets Ana's key in again;
    /// SO-R14 (the archive's mesh not put back) leaves the books in the new
    /// mesh, away from the company's other servers; SO-R15 (the archive's
    /// books not put back) leaves the company on the books it had.
    #[tokio::test]
    async fn a_restored_archive_gives_back_its_books_with_the_people_as_they_are_now() {
        let node = node().await;
        let (old_node, (ana, ana_key), bo_key) = acme_with_people(&node).await;
        acme_changes(
            &node,
            &[r#"mutation { setClosingDate(date: "2026-01-31") { closingDate } }"#],
        )
        .await;
        let (archive, new_node) = start_acme_over(&node).await;
        assert_eq!(
            acme_closing_date(&node).await,
            Value::Null,
            "new books start open"
        );
        let (_, granted) = company_query(
            &node,
            "acme",
            OPERATOR,
            r#"mutation { grantAccess(name: "Cy", role: READ) { userId key } }"#,
        )
        .await;
        let cy = granted["data"]["grantAccess"]["userId"]
            .as_str()
            .unwrap_or_else(|| panic!("{granted}"))
            .to_owned();
        let cy_key = granted["data"]["grantAccess"]["key"]
            .as_str()
            .expect("a key")
            .to_owned();
        for change in [
            format!(r#"mutation {{ revokeAccess(userId: "{ana}") }}"#),
            r#"mutation { setLabel(label: "Acme Inc") }"#.to_owned(),
        ] {
            let (_, body) = company_query(&node, "acme", OPERATOR, &change).await;
            assert!(body["errors"].is_null(), "{change}: {body}");
        }

        let restored = node_query(
            &node.application,
            RESTORE,
            json!({ "name": "acme", "archive": archive, "confirm": "acme" }),
        )
        .await;
        let answer = &restored["data"]["restoreLedgerArchive"];
        assert_eq!(answer["ledger"]["served"], true, "{restored}");
        assert_eq!(answer["ledger"]["nodeId"], old_node.as_str(), "{restored}");
        assert_eq!(answer["ledger"]["label"], "Acme Inc", "{restored}");
        assert_eq!(answer["restored"]["id"], archive.as_str());
        assert_eq!(answer["people"], 1, "Cy: {restored}");
        let replaced = answer["archive"]["id"].as_str().expect("an id").to_owned();
        assert_eq!(
            answer["archive"],
            json!({ "id": replaced, "kind": "restore", "nodeId": new_node, "accounts": 0, "people": 1 })
        );
        let folder = node.ledgers_directory().join("acme");
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(folder.join("ledger.json")).expect("settings"),
        )
        .expect("JSON");
        assert_eq!(settings["p2p"]["meshId"], "acme-books", "{settings}");
        assert_eq!(archive_identifiers(&node).await, vec![replaced.clone()]);
        assert_eq!(acme_closing_date(&node).await, "2026-01-31");

        for when in ["restored", "restarted"] {
            let (status, seen) = company_query(
                &node,
                "acme",
                &cy_key,
                "{ me { userId label } accounts { name } }",
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{when}: {seen}");
            assert_eq!(seen["data"]["me"]["userId"], cy.as_str(), "{when}");
            assert_eq!(
                seen["data"]["accounts"],
                json!([{ "name": "Assets:Bank" }]),
                "{when}"
            );
            for key in [&ana_key, &bo_key] {
                let (status, _) = as_ana(&node, key).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{when}: revoked");
            }
            let restarted = restart(&node.application, "acme").await;
            assert_eq!(
                restarted["data"]["restartLedger"]["served"], true,
                "{restarted}"
            );
        }

        let back = node_query(
            &node.application,
            RESTORE,
            json!({ "name": "acme", "archive": replaced, "confirm": "acme" }),
        )
        .await;
        assert_eq!(
            back["data"]["restoreLedgerArchive"]["ledger"]["nodeId"],
            new_node.as_str(),
            "{back}"
        );
        let (status, seen) = company_query(&node, "acme", &cy_key, "{ accounts { name } }").await;
        assert_eq!(status, StatusCode::OK, "{seen}");
        assert_eq!(seen["data"]["accounts"], json!([]), "the new books again");
        assert_eq!(acme_closing_date(&node).await, Value::Null);
        node.admin.stop_all().await;
    }

    /// 015 unit 2: a restore the node refuses changes nothing — the
    /// company stays on its books, the archive stays listed — for the config
    /// file's company, a wrong confirmName, an archive that isn't one (a path
    /// included), an archive whose mesh another company now has, one whose
    /// `auth.adminNodes` leave this server out, one whose node key doesn't
    /// load, one whose node key another company now has, and a company with
    /// bank connections and Plaid off for it here, saying `plaidOff` (024).
    ///
    /// Bug-catch: SO-R58 (`plaidOff` left out); SO-R16 (`auth.adminNodes` not
    /// looked at) puts back books whose people this server can't keep right:
    /// no server counts what it writes; SO-R17 (another company's mesh not
    /// looked at) and SO-R22 (another company's node key not looked at, M-2)
    /// stop the company and leave it unserved; SO-R23 (the archive's key not
    /// read first) puts back books that can't start, which no restore can
    /// then undo.
    #[tokio::test]
    async fn a_restore_the_node_refuses_changes_nothing() {
        use crate::secret_store::{Secret, SecretStore, StoreKey};
        let node = node().await;
        let (_, (_, ana_key), _) = acme_with_people(&node).await;
        let (archive, new_node) = start_acme_over(&node).await;
        let folder = node.ledgers_directory().join("acme");
        let archived_settings = folder.join("archives").join(&archive).join("ledger.json");
        let refusal = |name: &'static str, archive: String, confirm: &'static str| {
            let application = node.application.clone();
            async move {
                let refused = node_query(
                    &application,
                    RESTORE,
                    json!({ "name": name, "archive": archive, "confirm": confirm }),
                )
                .await;
                code(&refused).map(str::to_owned)
            }
        };
        for (name, archive, confirm, expected) in [
            ("default", archive.clone(), "default", "INVALID_INPUT"),
            ("acme", archive.clone(), "acme-typo", "NAME_MISMATCH"),
            (
                "acme",
                "20990101T000000Z-clean-slate".to_owned(),
                "acme",
                "NO_SUCH_ARCHIVE",
            ),
            ("acme", "../acme".to_owned(), "acme", "NO_SUCH_ARCHIVE"),
        ] {
            assert_eq!(
                refusal(name, archive, confirm).await.as_deref(),
                Some(expected),
                "{name}"
            );
        }

        // Beta signs in acme's old mesh: two companies can't sign under one.
        let added = node_query(
            &node.application,
            "mutation($settings: String) { addLedger(name: \"beta\", settings: $settings) { name } }",
            json!({ "settings": r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "acme-books" } }"# }),
        )
        .await;
        assert!(added["errors"].is_null(), "{added}");
        assert_eq!(
            refusal("acme", archive.clone(), "acme").await.as_deref(),
            Some("LEDGER_CONFLICT")
        );
        let removed = node_query(
            &node.application,
            "mutation { removeLedger(name: \"beta\") { name } }",
            json!({}),
        )
        .await;
        assert!(removed["errors"].is_null(), "{removed}");

        let original = std::fs::read_to_string(&archived_settings).expect("the archive's settings");
        let mut outside: Value = serde_json::from_str(&original).expect("JSON");
        outside["auth"] = json!({ "adminNodes": [new_node] });
        std::fs::write(&archived_settings, outside.to_string()).expect("adminNodes");
        assert_eq!(
            refusal("acme", archive.clone(), "acme").await.as_deref(),
            Some("NOT_AN_ADMIN_NODE")
        );
        std::fs::write(&archived_settings, &original).expect("as it was");

        let archived_key = folder.join("archives").join(&archive).join("iroh.secret");
        let key_bytes = std::fs::read(&archived_key).expect("the archive's key");
        std::fs::write(&archived_key, "not a key").expect("a key that doesn't load");
        assert_eq!(
            refusal("acme", archive.clone(), "acme").await.as_deref(),
            Some("INVALID_INPUT")
        );
        std::fs::write(&archived_key, &key_bytes).expect("as it was");

        // Gamma now holds acme's old node key: two meshes, one node id.
        let added = node_query(
            &node.application,
            "mutation($settings: String) { addLedger(name: \"gamma\", settings: $settings) { name } }",
            json!({ "settings": r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "gamma-books" } }"# }),
        )
        .await;
        assert!(added["errors"].is_null(), "{added}");
        if let Some(crate::ledgers::Taken::Running(Some(running))) =
            node.ledgers.take("gamma").await
        {
            super::stop("gamma", *running).await;
        }
        std::fs::copy(
            &archived_key,
            node.ledgers_directory().join("gamma/iroh.secret"),
        )
        .expect("acme's old key");
        let restarted = restart(&node.application, "gamma").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert_eq!(
            refusal("acme", archive.clone(), "acme").await.as_deref(),
            Some("LEDGER_CONFLICT")
        );
        let removed = node_query(
            &node.application,
            "mutation { removeLedger(name: \"gamma\") { name } }",
            json!({}),
        )
        .await;
        assert!(removed["errors"].is_null(), "{removed}");

        let key = StoreKey::generate();
        let mut store = SecretStore::open(&folder, "acme", &key).expect("store");
        store
            .put("plaid/items/item1/access_token", &Secret::new("access-x"))
            .expect("a connection");
        let refused = node_query(
            &node.application,
            RESTORE,
            json!({ "name": "acme", "archive": archive, "confirm": "acme" }),
        )
        .await;
        assert_eq!(code(&refused), Some("BANKS_CONNECTED"), "{refused}");
        assert_eq!(
            banks_extensions(&refused),
            (&Value::Null, &json!(true)),
            "Plaid off: no names, and plaidOff: {refused}"
        );

        assert_eq!(archive_identifiers(&node).await, vec![archive]);
        let (status, still) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK, "{still}");
        assert_eq!(still["data"]["accounts"], json!([]), "still the new books");
        node.admin.stop_all().await;
    }

    /// 015 unit 2: an archive lists who made it, what its books held and its
    /// size; it downloads as stored — every record, signed — or as a clean
    /// Beancount file titled with the company's label; an archive from unit
    /// 1, without counts, has them worked out and saved the first time it is
    /// listed; and a delete takes it off the list and the disk for good,
    /// after a wrong confirmName changed nothing.
    ///
    /// Bug-catch: SO-R18 (unit 1's archives never counted) lists them
    /// without counts for good; SO-R19 (the delete leaves the files) keeps
    /// what the operator deleted on the disk; SO-R21 (a delete without the
    /// name) deletes an archive on one wrong request.
    #[tokio::test]
    async fn an_archive_is_listed_downloaded_and_deleted_for_good() {
        let node = node().await;
        acme_with_people(&node).await;
        for change in [
            r#"mutation { openAccount(name: "Equity:Opening", date: "2026-01-01") }"#,
            r#"mutation { appendTransaction(input: { date: "2026-01-02", narration: "opening", postings: [
                { account: "Assets:Bank", amount: { number: "100", currency: "USD" } },
                { account: "Equity:Opening" }] }) { txid } }"#,
        ] {
            let (_, body) = company_query(&node, "acme", OPERATOR, change).await;
            assert!(body["errors"].is_null(), "{change}: {body}");
        }
        let (archive, _) = start_acme_over(&node).await;
        let folder = node.ledgers_directory().join("acme");
        let described = folder.join("archives").join(&archive).join("archive.json");

        let listed = node_query(&node.application, ARCHIVES, json!({ "name": "acme" })).await;
        let first = &listed["data"]["ledgerArchives"][0];
        assert_eq!(first["by"], "operator", "{listed}");
        assert_eq!(
            [&first["entries"], &first["accounts"], &first["people"]],
            [&json!(1), &json!(2), &json!(1)],
            "{listed}"
        );
        assert!(
            first["bytes"].as_f64().is_some_and(|bytes| bytes > 0.0),
            "{listed}"
        );

        let mut unit_one: Value =
            serde_json::from_str(&std::fs::read_to_string(&described).expect("archive.json"))
                .expect("JSON");
        unit_one
            .as_object_mut()
            .expect("an object")
            .remove("counts");
        unit_one.as_object_mut().expect("an object").remove("by");
        std::fs::write(&described, unit_one.to_string()).expect("as unit 1 wrote it");
        let listed = node_query(&node.application, ARCHIVES, json!({ "name": "acme" })).await;
        assert_eq!(
            listed["data"]["ledgerArchives"][0]["accounts"], 2,
            "{listed}"
        );
        assert_eq!(listed["data"]["ledgerArchives"][0]["by"], Value::Null);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&described).expect("archive.json"))
                .expect("JSON");
        assert_eq!(saved["counts"]["entries"], 1, "saved: {saved}");

        let file = |form: &'static str| {
            let (application, archive) = (node.application.clone(), archive.clone());
            async move {
                let answer = node_query(
                    &application,
                    ARCHIVE_FILE,
                    json!({ "name": "acme", "archive": archive, "form": form }),
                )
                .await;
                answer["data"]["ledgerArchiveFile"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{form}: {answer}"))
                    .to_owned()
            }
        };
        let stored = file("AS_STORED").await;
        assert_eq!(
            stored,
            std::fs::read_to_string(folder.join("archives").join(&archive).join("ledger.bean"))
                .expect("the archived books")
        );
        assert!(stored.contains("openledger-access"), "every record");
        let clean = file("CLEAN").await;
        assert!(clean.contains("Acme"), "titled: {clean}");
        assert!(clean.contains("open Assets:Bank"), "{clean}");
        assert!(clean.contains("opening"), "{clean}");
        assert!(!clean.contains("openledger-access"), "{clean}");

        let refused = node_query(
            &node.application,
            DELETE_ARCHIVE,
            json!({ "name": "acme", "archive": archive, "confirm": "acme-typo" }),
        )
        .await;
        assert_eq!(code(&refused), Some("NAME_MISMATCH"), "{refused}");
        assert_eq!(archive_identifiers(&node).await, vec![archive.clone()]);
        let deleted = node_query(
            &node.application,
            DELETE_ARCHIVE,
            json!({ "name": "acme", "archive": archive, "confirm": "acme" }),
        )
        .await;
        assert_eq!(
            deleted["data"]["deleteLedgerArchive"],
            json!({ "id": archive, "people": 1 }),
            "{deleted}"
        );
        assert!(archive_identifiers(&node).await.is_empty());
        let left: Vec<_> = std::fs::read_dir(folder.join("archives"))
            .expect("the archives folder")
            .collect();
        assert!(left.is_empty(), "nothing left on the disk");
        let gone = node_query(
            &node.application,
            ARCHIVE_FILE,
            json!({ "name": "acme", "archive": archive, "form": "AS_STORED" }),
        )
        .await;
        assert_eq!(code(&gone), Some("NO_SUCH_ARCHIVE"), "{gone}");
        node.admin.stop_all().await;
    }

    const KEEP_ACCOUNTS: &str = "mutation($name: String!, $confirm: String!) { startLedgerOver(name: $name, keep: KEEP_ACCOUNTS, confirmName: $confirm) { archive { id kind accounts entries } people accounts } }";
    const ACCOUNTS: &str =
        "{ accounts { name openedOn closedOn currencies metadata { key value } } }";

    /// Run each of `changes` on `acme` with the operator key.
    async fn acme_changes(node: &Node, changes: &[&str]) {
        for change in changes {
            let (_, body) = company_query(node, "acme", OPERATOR, change).await;
            assert!(body["errors"].is_null(), "{change}: {body}");
        }
    }

    /// `acme`'s closing date (023), as the operator reads it.
    async fn acme_closing_date(node: &Node) -> Value {
        let (_, body) = company_query(node, "acme", OPERATOR, "{ closingDate }").await;
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["closingDate"].clone()
    }

    /// The UI's records of `record_type` in `acme`: each one's date,
    /// description, `by` and `ui-label`.
    async fn acme_records(node: &Node, record_type: &str) -> Vec<Value> {
        let (_, body) = company_query(
            node,
            "acme",
            OPERATOR,
            &format!(
                r#"{{ records(type: "{record_type}") {{ date description metadata {{ key value }} }} }}"#
            ),
        )
        .await;
        body["data"]["records"]
            .as_array()
            .unwrap_or_else(|| panic!("{body}"))
            .iter()
            .map(|record| {
                let key = |name: &str| {
                    record["metadata"]
                        .as_array()
                        .expect("metadata")
                        .iter()
                        .find(|entry| entry["key"] == name)
                        .map_or(Value::Null, |entry| entry["value"].clone())
                };
                json!({
                    "date": record["date"],
                    "description": record["description"],
                    "by": key("by"),
                    "label": key("ui-label"),
                })
            })
            .collect()
    }

    /// How many times `text` is in `acme`'s `.bean`.
    fn in_acme_books(node: &Node, text: &str) -> usize {
        std::fs::read_to_string(node.ledgers_directory().join("acme/ledger.bean"))
            .expect("the books")
            .matches(text)
            .count()
    }

    /// 015 unit 3: `KEEP_ACCOUNTS` keeps each account open now as it is —
    /// opened on its earliest date (the UI's 1970-01-01 included), with all
    /// its currencies and its metadata as it stands, an `updateAccount` since
    /// the `open` included and the node's `entered-by` left out — on books
    /// with no entries; a closed account stays in the archive, and so does
    /// a record of the UI's that is not a company setting. Finished a second
    /// time, it opens nothing twice. The old books closed through January
    /// (023), the new ones are open: the accounts opened then are kept.
    ///
    /// Bug-catch: SO-R24 (the accounts not read) keeps none; SO-R25 (the
    /// accounts opened today) refuses every older bank transaction the UI
    /// posts to them; SO-R26 (their metadata dropped) loses the UI's names
    /// and types; SO-R27 (closed accounts kept) opens what the company
    /// closed; SO-R30 (an account already open not looked at) fails a second
    /// finish; SO-R31 (the node's own keys kept) fails the first, for an
    /// account a person opened: in both the company isn't served.
    #[tokio::test]
    async fn a_company_started_over_keeping_its_accounts_has_them_as_they_are() {
        let node = node().await;
        let (_, (_, ana_key), _) = acme_with_people(&node).await;
        acme_changes(
            &node,
            &[
                r#"mutation { openAccount(name: "Expenses:Fees", date: "1970-01-01", currencies: ["USD", "EUR"], metadata: [{ key: "ui-name", value: "Bank fees" }, { key: "ui-type", value: "Expense" }]) }"#,
                r#"mutation { openAccount(name: "Equity:Opening", date: "2026-01-01") }"#,
                r#"mutation { updateAccount(name: "Assets:Bank", metadata: [{ key: "ui-name", value: "Checking" }, { key: "ui-cash-flow", value: "operating" }]) }"#,
                r#"mutation { openAccount(name: "Assets:Old", date: "2025-01-01") }"#,
                r#"mutation { closeAccount(name: "Assets:Old", date: "2025-06-30") }"#,
                r#"mutation { appendTransaction(input: { date: "2026-01-02", narration: "opening", postings: [
                    { account: "Assets:Bank", amount: { number: "100", currency: "USD" } },
                    { account: "Equity:Opening" }] }) { txid } }"#,
                r#"mutation { writeRecord(type: "ui-reconciliation", description: "Assets:Bank 2026-01") { id } }"#,
            ],
        )
        .await;
        // Opened by Ana, with her `entered-by`.
        let (_, opened) = company_query(
            &node,
            "acme",
            &ana_key,
            r#"mutation { openAccount(name: "Income:Sales", date: "2026-01-01") }"#,
        )
        .await;
        assert!(opened["errors"].is_null(), "{opened}");
        acme_changes(
            &node,
            &[r#"mutation { setClosingDate(date: "2026-01-31") { closingDate } }"#],
        )
        .await;

        let started = node_query(
            &node.application,
            KEEP_ACCOUNTS,
            json!({ "name": "acme", "confirm": "acme" }),
        )
        .await;
        let answer = &started["data"]["startLedgerOver"];
        assert_eq!(answer["accounts"], 4, "{started}");
        assert_eq!(answer["people"], 1, "{started}");
        assert_eq!(answer["archive"]["kind"], "keep-accounts", "{started}");
        assert_eq!(
            [
                &answer["archive"]["accounts"],
                &answer["archive"]["entries"]
            ],
            [&json!(4), &json!(1)]
        );
        let kept = json!([
            { "name": "Assets:Bank", "openedOn": "2026-01-01", "closedOn": null, "currencies": [],
              "metadata": [{ "key": "ui-cash-flow", "value": "operating" }, { "key": "ui-name", "value": "Checking" }] },
            { "name": "Equity:Opening", "openedOn": "2026-01-01", "closedOn": null, "currencies": [], "metadata": [] },
            { "name": "Expenses:Fees", "openedOn": "1970-01-01", "closedOn": null, "currencies": ["EUR", "USD"],
              "metadata": [{ "key": "ui-name", "value": "Bank fees" }, { "key": "ui-type", "value": "Expense" }] },
            { "name": "Income:Sales", "openedOn": "2026-01-01", "closedOn": null, "currencies": [], "metadata": [] },
        ]);
        let (_, accounts) = company_query(&node, "acme", OPERATOR, ACCOUNTS).await;
        assert_eq!(accounts["data"]["accounts"], kept, "{accounts}");
        assert_eq!(in_acme_books(&node, "\"opening\""), 0, "no entries");
        assert_eq!(
            acme_closing_date(&node).await,
            Value::Null,
            "the books open"
        );
        assert!(acme_records(&node, "ui-reconciliation").await.is_empty());
        let (status, _) = as_ana(&node, &ana_key).await;
        assert_eq!(status, StatusCode::OK);

        // Finished again, as after a crash between the commit and the
        // marker's removal: nothing is opened twice.
        let folder = node.ledgers_directory().join("acme");
        let (books, _, _) = node.ledgers.books_of("acme").await.expect("served");
        let again = {
            let service = books.read().await;
            let mut again = crate::start_over::read_kept(&service, None);
            again.accounts = crate::start_over::read_accounts(&service);
            again
        };
        drop(books);
        crate::start_over::begin_writing_again(&folder, again).expect("the marker back");
        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert_eq!(in_acme_books(&node, "open Expenses:Fees"), 1);
        let (_, accounts) = company_query(&node, "acme", OPERATOR, ACCOUNTS).await;
        assert_eq!(accounts["data"]["accounts"], kept, "{accounts}");
        node.admin.stop_all().await;
    }

    /// 015 unit 3's review: an account whose metadata, `open` and
    /// `updateAccount`s together, is more than one `open` may hold is
    /// refused for `KEEP_ACCOUNTS` before anything moves — named, the
    /// company served again on its books, no archive and no marker — and a
    /// clean slate still works.
    ///
    /// Bug-catch: SO-R32 (what is kept not checked first) archives the books
    /// and leaves the company unserved at every restart, the `open` refused.
    #[tokio::test]
    async fn an_account_too_big_for_one_open_is_refused_before_anything_moves() {
        let node = node().await;
        acme_with_people(&node).await;
        let keys = |from: usize| {
            (from..from + 60)
                .map(|number| format!(r#"{{ key: "ui-key-{number}", value: "x" }}"#))
                .collect::<Vec<_>>()
                .join(", ")
        };
        acme_changes(
            &node,
            &[
                &format!(
                    r#"mutation {{ openAccount(name: "Expenses:Fees", date: "2026-01-01", metadata: [{}]) }}"#,
                    keys(0)
                ),
                &format!(
                    r#"mutation {{ updateAccount(name: "Expenses:Fees", metadata: [{}]) }}"#,
                    keys(60)
                ),
            ],
        )
        .await;

        let refused = node_query(
            &node.application,
            KEEP_ACCOUNTS,
            json!({ "name": "acme", "confirm": "acme" }),
        )
        .await;
        assert_eq!(code(&refused), Some("INVALID_INPUT"), "{refused}");
        assert!(
            refused.to_string().contains("Expenses:Fees"),
            "names the account: {refused}"
        );
        let folder = node.ledgers_directory().join("acme");
        assert!(!folder.join(crate::start_over::MARKER_FILE).exists());
        assert!(archive_identifiers(&node).await.is_empty());
        let (_, accounts) = company_query(&node, "acme", OPERATOR, ACCOUNTS).await;
        assert_eq!(
            accounts["data"]["accounts"].as_array().map(Vec::len),
            Some(2),
            "its own books, served: {accounts}"
        );

        let (archive, _) = start_acme_over(&node).await;
        assert!(!archive.is_empty());
        node.admin.stop_all().await;
    }

    /// 015 unit 3: the UI's dimensions and their values are company
    /// settings: a clean slate keeps them, in their order, as they were;
    /// and a restore writes into the archive's books the ones the company
    /// has now that those lack — a value added since — without writing
    /// twice the ones they hold.
    ///
    /// Bug-catch: SO-R28 (the UI's records not read) starts the company with
    /// no dimensions; SO-R29 (a record the books hold not looked at) writes
    /// each kept dimension twice into the restored books.
    #[tokio::test]
    async fn dimensions_are_kept_with_a_clean_slate_and_on_a_restore() {
        let node = node().await;
        acme_with_people(&node).await;
        acme_changes(
            &node,
            &[
                r#"mutation { writeRecord(type: "ui-dimension", description: "project", date: "2026-01-01", metadata: [{ key: "ui-label", value: "Project" }]) { id } }"#,
                r#"mutation { writeRecord(type: "ui-dimension-value", description: "project P-104", date: "2026-01-02", metadata: [{ key: "ui-label", value: "Kitchen remodel" }]) { id } }"#,
            ],
        )
        .await;
        let dimension = json!({ "date": "2026-01-01", "description": "project", "by": "operator", "label": "Project" });
        let kitchen = json!({ "date": "2026-01-02", "description": "project P-104", "by": "operator", "label": "Kitchen remodel" });
        let (archive, _) = start_acme_over(&node).await;
        let (_, accounts) = company_query(&node, "acme", OPERATOR, ACCOUNTS).await;
        assert_eq!(accounts["data"]["accounts"], json!([]), "a clean slate");
        assert_eq!(
            acme_records(&node, "ui-dimension").await,
            vec![dimension.clone()]
        );
        assert_eq!(
            acme_records(&node, "ui-dimension-value").await,
            vec![kitchen.clone()]
        );

        acme_changes(
            &node,
            &[r#"mutation { writeRecord(type: "ui-dimension-value", description: "project P-200", date: "2026-02-01", metadata: [{ key: "ui-label", value: "Garage" }]) { id } }"#],
        )
        .await;
        let restored = node_query(
            &node.application,
            RESTORE,
            json!({ "name": "acme", "archive": archive, "confirm": "acme" }),
        )
        .await;
        assert_eq!(
            restored["data"]["restoreLedgerArchive"]["ledger"]["served"], true,
            "{restored}"
        );
        assert_eq!(acme_records(&node, "ui-dimension").await, vec![dimension]);
        assert_eq!(
            acme_records(&node, "ui-dimension-value").await,
            vec![
                kitchen,
                json!({ "date": "2026-02-01", "description": "project P-200", "by": "operator", "label": "Garage" }),
            ]
        );
        let (_, accounts) = company_query(&node, "acme", OPERATOR, ACCOUNTS).await;
        assert_eq!(
            accounts["data"]["accounts"][0]["name"], "Assets:Bank",
            "the archive's books: {accounts}"
        );
        node.admin.stop_all().await;
    }

    const START_OVER_BANKS: &str = "mutation($name: String!, $keep: StartOverKeep!, $confirm: String!, $removeBanks: Boolean!) { startLedgerOver(name: $name, keep: $keep, confirmName: $confirm, removeBanks: $removeBanks) { archive { id kind banks accounts } accounts removedBanks } }";
    const ITEM: &str = crate::plaid::tests::ITEM_IDENTIFIER;

    /// A node whose Plaid calls go to a mock, and company `acme` as
    /// [`acme_with_people`] has it with Plaid on and one bank connected:
    /// First Platypus Bank, its checking account (`acc1`) mapped to
    /// `Assets:Bank` from 2026-01-01.
    async fn acme_with_a_bank() -> (Node, crate::plaid::tests::MockPlaid) {
        acme_with_a_bank_importing("inbox").await
    }

    /// [`acme_with_a_bank`], its `plaid.webhookImport` `import`.
    async fn acme_with_a_bank_importing(import: &str) -> (Node, crate::plaid::tests::MockPlaid) {
        let mock = crate::plaid::tests::MockPlaid::default();
        let environment = crate::plaid::PlaidNodeEnvironment {
            base_url: Some(mock.serve().await),
            ..crate::plaid::tests::environment()
        };
        let node = node_with(Arc::new(environment)).await;
        acme_with_people_and(
            &node,
            &format!(
                r#"{{ "signing": {{ "enabled": true }}, "p2p": {{ "meshId": "acme-books" }}, "plaid": {{ "enabled": true, "webhookImport": "{import}" }} }}"#
            ),
        )
        .await;
        let plaid = acme_plaid(&node).await;
        plaid
            .connect(crate::plaid::tests::connect_token())
            .await
            .expect("connected");
        plaid
            .map_account(ITEM, "acc1", "Assets:Bank", day("2026-01-01"))
            .await
            .expect("mapped");
        (node, mock)
    }

    fn day(text: &str) -> chrono::NaiveDate {
        text.parse().expect("a date")
    }

    async fn acme_plaid(node: &Node) -> Arc<crate::plaid::PlaidService> {
        node.ledgers.plaid_of("acme").await.expect("Plaid on")
    }

    /// Each of `acme`'s bank accounts: its bank, its id, and the ledger
    /// account it is mapped to.
    async fn acme_mappings(node: &Node) -> Vec<(String, String, Option<String>)> {
        acme_plaid(node)
            .await
            .connections()
            .await
            .expect("connections")
            .into_iter()
            .flat_map(|connection| {
                let item = connection.item_identifier;
                connection.accounts.into_iter().map(move |account| {
                    (
                        item.clone(),
                        account.account_identifier,
                        account.ledger_account,
                    )
                })
            })
            .collect()
    }

    /// Start `acme` over with `keep`.
    async fn start_acme(node: &Node, keep: &str, remove_banks: bool) -> Value {
        node_query(
            &node.application,
            START_OVER_BANKS,
            json!({ "name": "acme", "keep": keep, "confirm": "acme", "removeBanks": remove_banks }),
        )
        .await
    }

    /// The transaction ids in `acme`'s bank inbox, sorted.
    async fn inbox_identifiers(node: &Node) -> Vec<String> {
        let (_, body) = company_query(
            node,
            "acme",
            OPERATOR,
            "{ bankInbox { transactions { transactionId } } }",
        )
        .await;
        let mut identifiers: Vec<String> = body["data"]["bankInbox"]["transactions"]
            .as_array()
            .unwrap_or_else(|| panic!("{body}"))
            .iter()
            .map(|transaction| {
                transaction["transactionId"]
                    .as_str()
                    .expect("an id")
                    .to_owned()
            })
            .collect();
        identifiers.sort();
        identifiers
    }

    /// Fetch `item`'s new transactions into `acme`'s inbox.
    async fn fetch_into_inbox(node: &Node, item: &str) {
        let (_, body) = company_query(
            node,
            "acme",
            OPERATOR,
            &format!(r#"mutation {{ fetchBankTransactions(itemId: "{item}") {{ added }} }}"#),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");
    }

    /// A `/transactions/sync` page adding `identifiers` to `acc1`.
    fn synchronize_page_of(identifiers: &[&str]) -> Value {
        json!({
            "added": identifiers
                .iter()
                .map(|identifier| crate::plaid::tests::synchronize_transaction(identifier, "acc1", 12.0, "2026-11-01", false))
                .collect::<Vec<_>>(),
            "modified": [], "removed": [], "next_cursor": "c1", "has_more": false,
        })
    }

    /// Wait up to five seconds for `ready`.
    async fn eventually<F: std::future::Future<Output = bool>>(mut ready: impl FnMut() -> F) {
        for _ in 0..100 {
            if ready().await {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("not ready after five seconds");
    }

    /// 015 unit 4: an option that removes the company's banks does it only
    /// with `removeBanks` — refused otherwise, naming them, with nothing
    /// changed and nothing asked of Plaid — and then removes each at Plaid
    /// and here, names them in the answer, and keeps their mappings, never a
    /// token, in the archive's `banks.json`, and the refusal names them in
    /// `extensions.banks` too (024).
    ///
    /// Bug-catch: SO-R57 (the names left out of the extension, so a reader
    /// takes them from the message's words); SO-R33 (removeBanks not asked for) removes a company's
    /// banks for good on a request that never mentioned them; SO-R34 (the
    /// mappings not archived) loses what each bank account was mapped to.
    #[tokio::test]
    async fn a_start_over_removes_the_banks_only_when_told_and_archives_their_mappings() {
        let (node, mock) = acme_with_a_bank().await;
        let refused = start_acme(&node, "CLEAN_SLATE", false).await;
        assert_eq!(code(&refused), Some("BANKS_CONNECTED"), "{refused}");
        assert!(
            refused.to_string().contains("First Platypus Bank"),
            "{refused}"
        );
        assert_eq!(
            banks_extensions(&refused),
            (&json!(["First Platypus Bank"]), &Value::Null),
            "the banks named in the extension: {refused}"
        );
        assert!(!mock.paths().iter().any(|path| path == "/item/remove"));
        assert_eq!(acme_mappings(&node).await.len(), 2, "connected, served");
        assert!(archive_identifiers(&node).await.is_empty());

        let started = start_acme(&node, "CLEAN_SLATE", true).await;
        let answer = &started["data"]["startLedgerOver"];
        assert_eq!(
            answer["removedBanks"],
            json!(["First Platypus Bank"]),
            "{started}"
        );
        assert_eq!(answer["archive"]["banks"], 1, "{started}");
        assert!(mock.paths().iter().any(|path| path == "/item/remove"));
        assert!(acme_mappings(&node).await.is_empty());
        let folder = node.ledgers_directory().join("acme");
        assert_eq!(
            crate::plaid::connected_item_count(&folder).expect("the store"),
            0
        );
        let archive = answer["archive"]["id"].as_str().expect("an id");
        let banks = std::fs::read_to_string(
            folder
                .join("archives")
                .join(archive)
                .join(crate::start_over::BANKS_FILE),
        )
        .expect("banks.json");
        let archived: Vec<crate::plaid::BankConnection> =
            serde_json::from_str(&banks).expect("reads");
        assert_eq!(
            archived[0].accounts[0].ledger_account.as_deref(),
            Some("Assets:Bank")
        );
        assert!(
            !banks.contains(crate::plaid::tests::ACCESS_TOKEN),
            "never a token"
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 4: banks go only once every other check has passed — a kept
    /// account too big to write again refuses the start-over before Plaid is
    /// asked anything — and a bank Plaid won't remove stops it before the
    /// books move: `BANK_REMOVE_FAILED`, no archive, the company served on
    /// its books with its bank.
    ///
    /// Bug-catch: SO-R35 (a refused removal not stopping it) goes on past
    /// the bank Plaid kept, and the refusal no longer says Plaid refused it
    /// or which banks are gone; SO-R36 (the
    /// kept accounts not checked first) removes the banks for good and then
    /// refuses the start-over.
    #[tokio::test]
    async fn the_banks_are_removed_only_once_every_check_passes() {
        let (node, mock) = acme_with_a_bank().await;
        let keys = |from: usize| {
            (from..from + 60)
                .map(|number| format!(r#"{{ key: "ui-key-{number}", value: "x" }}"#))
                .collect::<Vec<_>>()
                .join(", ")
        };
        acme_changes(
            &node,
            &[
                &format!(
                    r#"mutation {{ openAccount(name: "Expenses:Fees", date: "2026-01-01", metadata: [{}]) }}"#,
                    keys(0)
                ),
                &format!(
                    r#"mutation {{ updateAccount(name: "Expenses:Fees", metadata: [{}]) }}"#,
                    keys(60)
                ),
            ],
        )
        .await;
        let refused = start_acme(&node, "KEEP_ACCOUNTS", true).await;
        assert_eq!(code(&refused), Some("INVALID_INPUT"), "{refused}");
        assert!(!mock.paths().iter().any(|path| path == "/item/remove"));
        assert_eq!(acme_mappings(&node).await.len(), 2);

        mock.fail("/item/remove", 500, "INTERNAL_SERVER_ERROR");
        let refused = start_acme(&node, "CLEAN_SLATE", true).await;
        assert_eq!(code(&refused), Some("BANK_REMOVE_FAILED"), "{refused}");
        assert!(
            refused.to_string().contains("none was removed"),
            "{refused}"
        );
        assert!(archive_identifiers(&node).await.is_empty());
        assert_eq!(acme_mappings(&node).await.len(), 2, "kept, served");
        let (_, accounts) = company_query(&node, "acme", OPERATOR, ACCOUNTS).await;
        assert_eq!(accounts["data"]["accounts"][0]["name"], "Assets:Bank");
        node.admin.stop_all().await;
    }

    /// 015 unit 4: `DROP_BANK_ACCOUNTS` keeps what `KEEP_ACCOUNTS` keeps but
    /// every account a bank connection is mapped to, and removes the banks.
    ///
    /// Bug-catch: SO-R37 (the banks' accounts not dropped) keeps them.
    #[tokio::test]
    async fn dropping_the_bank_accounts_keeps_every_other_account() {
        let (node, _mock) = acme_with_a_bank().await;
        acme_changes(
            &node,
            &[
                r#"mutation { openAccount(name: "Assets:Savings", date: "2026-01-01") }"#,
                r#"mutation { openAccount(name: "Expenses:Fees", date: "2026-01-01") }"#,
            ],
        )
        .await;
        acme_plaid(&node)
            .await
            .map_account(ITEM, "acc2", "Assets:Savings", day("2026-01-01"))
            .await
            .expect("mapped");
        let started = start_acme(&node, "DROP_BANK_ACCOUNTS", true).await;
        let answer = &started["data"]["startLedgerOver"];
        assert_eq!(answer["archive"]["kind"], "drop-bank-accounts", "{started}");
        assert_eq!(answer["accounts"], 1, "{started}");
        let (_, accounts) = company_query(&node, "acme", OPERATOR, "{ accounts { name } }").await;
        assert_eq!(
            accounts["data"]["accounts"],
            json!([{ "name": "Expenses:Fees" }])
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 4: `FETCH_AGAIN` keeps the accounts and the bank, its
    /// mapping as it was, archives the inbox, and fetches the bank's history
    /// again at once, from the start — no cursor — into an empty inbox, even
    /// for a company whose webhooks book straight into the books.
    ///
    /// Bug-catch: SO-R38 (the cursors kept) fetches only what came after the
    /// last fetch, and the inbox stays empty of what it held; SO-R39 (no
    /// fetch at once) leaves the inbox empty until the next sync; SO-R43
    /// (`webhookImport` followed) books the bank's whole history unread.
    #[tokio::test]
    async fn fetching_again_keeps_the_banks_and_fetches_their_history_into_an_empty_inbox() {
        let (node, mock) = acme_with_a_bank_importing("entries").await;
        mock.synchronize_page(synchronize_page_of(&["t1"]));
        fetch_into_inbox(&node, ITEM).await;
        assert_eq!(inbox_identifiers(&node).await, ["t1"]);

        mock.synchronize_page(synchronize_page_of(&["t1", "t2"]));
        let started = start_acme(&node, "FETCH_AGAIN", false).await;
        let answer = &started["data"]["startLedgerOver"];
        assert_eq!(answer["removedBanks"], json!([]), "{started}");
        assert_eq!(answer["accounts"], 1, "{started}");
        assert_eq!(
            [&answer["archive"]["kind"], &answer["archive"]["banks"]],
            [&json!("fetch-again"), &json!(1)]
        );
        let archive = answer["archive"]["id"].as_str().expect("an id");
        let archived_inbox = std::fs::read_to_string(
            node.ledgers_directory()
                .join("acme/archives")
                .join(archive)
                .join(crate::bank_inbox::BANK_INBOX_FILE),
        )
        .expect("the inbox archived");
        assert!(archived_inbox.contains("\"t1\""));

        eventually(|| async { inbox_identifiers(&node).await == ["t1", "t2"] }).await;
        let bodies = mock.synchronize_bodies();
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(
            bodies[1].get("cursor").is_none(),
            "from the start: {}",
            bodies[1]
        );
        assert_eq!(
            acme_mappings(&node).await[0],
            (
                ITEM.to_owned(),
                "acc1".to_owned(),
                Some("Assets:Bank".to_owned())
            )
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 4: a restore keeps the company's banks — no longer refused —
    /// and puts the archive's mappings back on the bank it had, clears a
    /// mapping to an account the restored books lack (a bank connected
    /// since), and has each bank fetch again from the start.
    ///
    /// Bug-catch: SO-R40 (the archive's mappings not put back) imports into
    /// the accounts of the books just archived; SO-R41 (a mapping to an
    /// account not open kept) imports into an account the books lack;
    /// SO-R42 (a restore keeping the cursors) never fetches again what the
    /// restored inbox lacks.
    #[tokio::test]
    async fn a_restore_puts_the_banks_mappings_back_and_fetches_again() {
        let (node, mock) = acme_with_a_bank().await;
        let started = start_acme(&node, "FETCH_AGAIN", false).await;
        let archive = started["data"]["startLedgerOver"]["archive"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{started}"))
            .to_owned();
        eventually(|| async { mock.synchronize_bodies().len() == 1 }).await;
        acme_changes(
            &node,
            &[r#"mutation { openAccount(name: "Assets:New", date: "2026-01-01") }"#],
        )
        .await;
        let plaid = acme_plaid(&node).await;
        for account in ["acc1", "acc2"] {
            plaid
                .map_account(ITEM, account, "Assets:New", day("2026-01-01"))
                .await
                .expect("mapped");
        }
        *mock.next_item.lock().unwrap() = Some("item2".to_owned());
        *mock.accounts.lock().unwrap() = Some(json!([
            { "account_id": "acc3", "name": "Plaid Card", "mask": "2222",
              "type": "credit", "subtype": "credit card", "balances": {} },
        ]));
        plaid
            .connect(crate::plaid::tests::connect_token())
            .await
            .expect("a second bank");
        plaid
            .map_account("item2", "acc3", "Assets:New", day("2026-01-01"))
            .await
            .expect("mapped");
        drop(plaid);
        fetch_into_inbox(&node, ITEM).await;
        assert!(mock.synchronize_bodies()[1].get("cursor").is_none());
        fetch_into_inbox(&node, ITEM).await;
        assert!(
            mock.synchronize_bodies()[2].get("cursor").is_some(),
            "a cursor before the restore"
        );

        let restored = node_query(
            &node.application,
            RESTORE,
            json!({ "name": "acme", "archive": archive, "confirm": "acme" }),
        )
        .await;
        assert_eq!(
            restored["data"]["restoreLedgerArchive"]["ledger"]["served"], true,
            "{restored}"
        );
        let mapped = |item: &str, account: &str, ledger: Option<&str>| {
            (
                item.to_owned(),
                account.to_owned(),
                ledger.map(str::to_owned),
            )
        };
        assert_eq!(
            acme_mappings(&node).await,
            [
                mapped(ITEM, "acc1", Some("Assets:Bank")),
                mapped(ITEM, "acc2", None),
                mapped("item2", "acc3", None),
            ]
        );
        fetch_into_inbox(&node, ITEM).await;
        let bodies = mock.synchronize_bodies();
        assert!(
            bodies[bodies.len() - 1].get("cursor").is_none(),
            "from the start: {bodies:?}"
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 4's review: books whose bank connections are still to be
    /// brought in line — a restore cut short after its commit — aren't
    /// served while Plaid is off for the company and its store holds banks:
    /// the marker stays, so turning Plaid on finishes it. With no banks
    /// left, they are.
    ///
    /// Bug-catch: SO-R44 (Plaid off not looked at) removes the marker, and
    /// the restore's mappings and forgotten cursors are lost for good.
    #[tokio::test]
    async fn bank_work_waits_for_plaid_when_it_is_off() {
        use crate::secret_store::{Secret, SecretStore, StoreKey};
        let node = node().await;
        acme_with_people(&node).await;
        let folder = node.ledgers_directory().join("acme");
        let mut store = SecretStore::open(&folder, "acme", &StoreKey::generate()).expect("store");
        store
            .put("plaid/items/item1/access_token", &Secret::new("access-x"))
            .expect("a bank");
        crate::start_over::begin_writing_banks_again(
            &folder,
            crate::start_over::Kept::default(),
            crate::start_over::Banks {
                forget_cursors: true,
                ..crate::start_over::Banks::default()
            },
        )
        .expect("the marker");
        let restarted = restart(&node.application, "acme").await;
        assert_ne!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert!(folder.join(crate::start_over::MARKER_FILE).exists());

        store
            .remove("plaid/items/item1/access_token")
            .expect("removed");
        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert!(!folder.join(crate::start_over::MARKER_FILE).exists());
        node.admin.stop_all().await;
    }

    /// A node whose Plaid-enabled ledgers call a mock that takes 300 ms to
    /// exchange a public token, with ledger `acme` added (Plaid on), and a
    /// connect to it under way.
    async fn node_connecting() -> (
        Node,
        crate::plaid::tests::MockPlaid,
        tokio::task::JoinHandle<Result<crate::plaid::BankConnection, crate::plaid::PlaidError>>,
    ) {
        let mock = crate::plaid::tests::MockPlaid::default();
        mock.delay(
            "/item/public_token/exchange",
            std::time::Duration::from_millis(300),
        );
        let environment = crate::plaid::PlaidNodeEnvironment {
            base_url: Some(mock.serve().await),
            ..crate::plaid::tests::environment()
        };
        let node = node_with(Arc::new(environment)).await;
        let added = add(
            &node.application,
            "acme",
            Some(r#"{ "plaid": { "enabled": true } }"#),
        )
        .await;
        assert!(added["errors"].is_null(), "{added}");
        let plaid = node.ledgers.plaid_of("acme").await.expect("Plaid on");
        let connecting =
            tokio::spawn(async move { plaid.connect("public-sandbox-xyz".to_owned()).await });
        while mock.paths().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        (node, mock, connecting)
    }

    /// 024: a start-over stopped after it removed some banks says so in its
    /// message and keeps what the refusal named in its extensions: a bank
    /// connected meanwhile is still named.
    ///
    /// Bug-catch: SO-R61 (`with_banks_removed` building its refusal anew, so
    /// the extension is lost on the one refusal that comes after banks went).
    #[test]
    fn a_refusal_after_banks_were_removed_keeps_what_it_names() {
        let named = super::refused_for_banks(
            "ledger \"acme\" has 1 bank connection(s) through Plaid",
            Some(super::BanksHeld::Named(vec!["Second Bank".to_owned()])),
        );
        let after = super::with_banks_removed(named, &["First Bank".to_owned()]);
        assert_eq!(after.code, "BANKS_CONNECTED");
        assert!(after.message.ends_with("for good: First Bank"), "{after:?}");
        let error = after.into_error();
        let extensions = serde_json::to_value(error.extensions).expect("extensions");
        assert_eq!(
            extensions,
            json!({ "code": "BANKS_CONNECTED", "banks": ["Second Bank"] })
        );
    }

    /// 007: a removal waits for a connect under way before it judges the
    /// store, so the token that connect stores is seen and the removal
    /// refused; the ledger's bank connections then work as before, and once
    /// the bank is disconnected the ledger is removed. The refusal names the
    /// bank in `extensions.banks` (024), read with the service closed.
    ///
    /// Bug-catch: a removal that does not close the service first moves aside
    /// the token a connect stores while it runs; one that does not reopen it
    /// on a refusal leaves every later connect and disconnect refused; SO-R59
    /// (the removal's refusal without the names).
    #[tokio::test]
    async fn a_removal_waits_for_a_connect_and_reopens_on_refusal() {
        let (node, _mock, connecting) = node_connecting().await;

        let refused = remove(&node.application, "acme").await;
        assert_eq!(code(&refused), Some("BANKS_CONNECTED"), "{refused}");
        let (banks, plaid_off) = banks_extensions(&refused);
        assert_eq!(banks.as_array().map(Vec::len), Some(1), "named: {refused}");
        assert!(banks[0].is_string() && plaid_off.is_null(), "{refused}");
        assert!(connecting.await.unwrap().is_ok());
        let plaid = node.ledgers.plaid_of("acme").await.expect("still served");
        assert!(!plaid.is_closed().await, "reopened after the refusal");
        assert!(plaid
            .disconnect(crate::plaid::tests::ITEM_IDENTIFIER.to_owned())
            .await
            .unwrap());
        let removed = remove(&node.application, "acme").await;
        assert!(
            removed["data"]["removeLedger"]["movedTo"].is_string(),
            "{removed}"
        );
    }

    /// 007: a restart waits for a connect under way before it opens the
    /// ledger's secret store again, so the restarted ledger lists the bank.
    ///
    /// Bug-catch: a stop that does not close the service opens the new store
    /// before the old instance's last write: the bank is missing from the
    /// list, and from the file at the next write.
    #[tokio::test]
    async fn a_restart_waits_for_a_connect_under_way() {
        let (node, _mock, connecting) = node_connecting().await;

        let restarted = restart(&node.application, "acme").await;
        assert!(restarted["errors"].is_null(), "{restarted}");
        assert!(connecting.await.unwrap().is_ok());
        let plaid = node.ledgers.plaid_of("acme").await.expect("Plaid on");
        assert_eq!(plaid.connections().await.unwrap().len(), 1);
    }

    /// 007 step 6d: `/ledgers/<name>/plaid/webhook` takes no API key and is
    /// answered by Plaid's signature alone: a signed call about a bank the
    /// ledger holds is taken (200), an unsigned one refused (401); a signed
    /// call about a bank it does not hold, a ledger without Plaid and a name
    /// not served answer 401 too, and a body past the cap is not read (413)
    /// for any name alike.
    ///
    /// Bug-catch: putting the route behind the API key refuses every webhook
    /// (Plaid has no key); leaving it off the router answers them all 404; a
    /// 404 for a name not served, or a 200 for a webhook Plaid sent someone
    /// else, tells strangers which companies the node serves with Plaid.
    #[tokio::test]
    async fn the_plaid_webhook_route_takes_plaids_signature_not_a_key() {
        let mock = crate::plaid::tests::MockPlaid::default();
        let signer = crate::plaid_webhook::tests::Signer::new("k1");
        *mock.webhook_key.lock().unwrap() = Some(signer.jwk(None));
        let environment = crate::plaid::PlaidNodeEnvironment {
            base_url: Some(mock.serve().await),
            ..crate::plaid::tests::environment()
        };
        let node = node_with(Arc::new(environment)).await;
        let added = add(
            &node.application,
            "acme",
            Some(r#"{ "plaid": { "enabled": true } }"#),
        )
        .await;
        assert!(added["errors"].is_null(), "{added}");
        let send = |path: &str, token: Option<String>, body: Vec<u8>| {
            let mut request = Request::builder()
                .method("POST")
                .uri(path)
                .header("host", "127.0.0.1")
                .header("content-type", "application/json");
            if let Some(token) = token {
                request = request.header("plaid-verification", token);
            }
            let request = request.body(Body::from(body)).expect("request");
            let application = node.application.clone();
            async move {
                application
                    .oneshot(request)
                    .await
                    .expect("response")
                    .status()
            }
        };
        let plaid = node.ledgers.plaid_of("acme").await.expect("Plaid on");
        plaid
            .connect("public-sandbox-xyz".to_owned())
            .await
            .expect("connected");
        let signed = |item_identifier: &str| {
            let body = format!(
                r#"{{"webhook_type":"ITEM","webhook_code":"WEBHOOK_UPDATE_ACKNOWLEDGED","item_id":"{item_identifier}"}}"#
            )
            .into_bytes();
            let token = signer.token(&body, chrono::Utc::now().timestamp());
            (body, token)
        };
        let (body, token) = signed(crate::plaid::tests::ITEM_IDENTIFIER);

        let path = "/ledgers/acme/plaid/webhook";
        // The first delivery is refused at once while the key is fetched in
        // the background; Plaid redelivers, and that one is taken.
        assert_eq!(
            send(path, Some(token.clone()), body.clone()).await,
            StatusCode::UNAUTHORIZED
        );
        let mut taken = false;
        for _ in 0..200 {
            if send(path, Some(token.clone()), body.clone()).await == StatusCode::OK {
                taken = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(taken, "the redelivery is taken once the key is fetched");
        assert_eq!(
            send(path, None, body.clone()).await,
            StatusCode::UNAUTHORIZED
        );
        // A webhook Plaid signed about a bank acme does not hold — one Plaid
        // sent someone else, replayed — answers as an unverified call does.
        let (stray, stray_token) = signed("other");
        assert_eq!(
            send(path, Some(stray_token), stray).await,
            StatusCode::UNAUTHORIZED,
            "a bank not held"
        );
        let about_no_bank =
            br#"{"webhook_type":"TRANSFER","webhook_code":"TRANSFER_EVENTS_UPDATE"}"#.to_vec();
        let no_bank_token = signer.token(&about_no_bank, chrono::Utc::now().timestamp());
        assert_eq!(
            send(path, Some(no_bank_token), about_no_bank).await,
            StatusCode::UNAUTHORIZED,
            "about no bank"
        );
        // A ledger without Plaid, and a name not served, answer as an
        // unverified call does: nothing tells a stranger which exist.
        for other in ["/plaid/webhook", "/ledgers/nobody/plaid/webhook"] {
            assert_eq!(
                send(other, Some(token.clone()), body.clone()).await,
                StatusCode::UNAUTHORIZED,
                "{other}"
            );
        }
        let big = vec![b' '; crate::plaid_webhook::MAXIMUM_WEBHOOK_BYTES + 1];
        assert_eq!(
            send(path, None, big.clone()).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            send("/ledgers/nobody/plaid/webhook", None, big).await,
            StatusCode::PAYLOAD_TOO_LARGE,
            "the cap is met before the name is looked up"
        );
    }

    /// 007 step 6e: `addLedger` refuses a Plaid ledger in the other Plaid
    /// environment than the node's Plaid ledgers — one served, or one whose
    /// folder is there but not served now — naming it; a ledger without Plaid
    /// is added whatever its environment.
    ///
    /// Bug-catch: a check of the served ledgers alone takes a production
    /// company beside a sandbox one that is down, and the next boot, serving
    /// the folders by name, refuses the production company whole.
    #[tokio::test]
    async fn plaid_ledgers_in_another_environment_are_refused() {
        let node = node_with(Arc::new(crate::plaid::tests::environment())).await;
        let plaid = |environment: &str| {
            format!(r#"{{ "plaid": {{ "enabled": true, "environment": "{environment}" }} }}"#)
        };
        let added = add(&node.application, "alpha", Some(&plaid("sandbox"))).await;
        assert!(added["errors"].is_null(), "{added}");
        let refused = add(&node.application, "beta", Some(&plaid("production"))).await;
        assert_eq!(code(&refused), Some("LEDGER_CONFLICT"), "{refused}");
        assert!(
            refused
                .to_string()
                .contains("ledger \\\"alpha\\\" uses Plaid's sandbox"),
            "{refused}"
        );
        let unplaid = add(
            &node.application,
            "beta",
            Some(r#"{ "plaid": { "enabled": false, "environment": "production" } }"#),
        )
        .await;
        assert!(unplaid["errors"].is_null(), "{unplaid}");

        // Only a folder in sandbox, not served now.
        let removed = remove(&node.application, "alpha").await;
        assert!(removed["errors"].is_null(), "{removed}");
        let down = node.ledgers_directory().join("gamma");
        std::fs::create_dir_all(&down).unwrap();
        std::fs::write(down.join(super::LEDGER_FILE), plaid("sandbox")).unwrap();
        let refused = add(&node.application, "delta", Some(&plaid("production"))).await;
        assert_eq!(code(&refused), Some("LEDGER_CONFLICT"), "{refused}");
        assert!(
            refused
                .to_string()
                .contains("ledger \\\"gamma\\\" (not served now)"),
            "{refused}"
        );
        let same = add(&node.application, "delta", Some(&plaid("sandbox"))).await;
        assert!(same["errors"].is_null(), "{same}");
    }

    /// 003 step 4: a removed ledger is stopped — its requests answer as a
    /// name not served, its books are whole in its `.bean` — and its folder
    /// is moved to `.removed/<name>-<UTC time>`; the next boot does not serve
    /// it, and a ledger added under its name is a new one. Its folder moved
    /// back by hand — here under another name — and restarted, it is served
    /// again with its books and its node id.
    ///
    /// Bug-catch: move the folder without stopping the ledger and its node id
    /// is never freed: moved back, the ledger is refused as a copy of itself.
    #[tokio::test]
    async fn a_removed_ledger_is_stopped_and_its_folder_moved_aside() {
        let node = node().await;
        let signing = r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "acme-books" } }"#;
        let added = add(&node.application, "acme", Some(signing)).await;
        let node_identifier = added["data"]["addLedger"]["nodeId"].clone();
        assert!(node_identifier.is_string(), "{added}");
        for account in ["Assets:Bank", "Income:Sales"] {
            let (_, body) = open_account(&node.application, "/ledgers/acme/graphql", account).await;
            assert!(body["errors"].is_null(), "{body}");
        }
        let (_, body) = post(
            &node.application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            json!({ "query": r#"mutation { appendTransaction(input: { date: "2026-01-02", narration: "acme sale", postings: [
                { account: "Assets:Bank", amount: { number: "5", currency: "USD" } },
                { account: "Income:Sales" }] }) { txid } }"# }),
        )
        .await;
        assert!(body["errors"].is_null(), "{body}");

        let removed = remove(&node.application, "acme").await;
        let moved = removed["data"]["removeLedger"]["movedTo"]
            .as_str()
            .unwrap_or_else(|| panic!("moved: {removed}"))
            .to_owned();
        let moved = Path::new(&moved);
        assert_eq!(
            moved.parent(),
            Some(node.ledgers_directory().join(".removed").as_path())
        );
        assert!(moved
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("acme-20") && name.ends_with('Z')));
        assert!(!node.ledgers_directory().join("acme").exists());
        let books = std::fs::read_to_string(moved.join("ledger.bean")).expect("the books moved");
        assert!(
            books.contains("acme sale"),
            "the journal was folded in: {books}"
        );
        assert!(
            !moved.join("ledger.bean.journal").exists(),
            "nothing left to fold in"
        );
        assert!(moved.join("ledger.json").is_file());

        let (status, body) =
            open_account(&node.application, "/ledgers/acme/graphql", "Assets:Cash").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(ledger_folders(&node.ledgers_directory())
            .expect("folders")
            .is_empty());

        let added = add(&node.application, "acme", None).await;
        assert_eq!(added["data"]["addLedger"]["served"], true, "{added}");
        let books = std::fs::read_to_string(node.ledgers_directory().join("acme/ledger.bean"))
            .unwrap_or_default();
        assert!(!books.contains("acme sale"), "a new ledger: {books}");

        std::fs::rename(moved, node.ledgers_directory().join("acme-restored")).expect("moved back");
        let restarted = restart(&node.application, "acme-restored").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert_eq!(
            restarted["data"]["restartLedger"]["nodeId"],
            node_identifier
        );
        let (_, body) = post(
            &node.application,
            "/ledgers/acme-restored/graphql",
            Some(OPERATOR),
            json!({ "query": "{ journal { narration } }" }),
        )
        .await;
        assert_eq!(
            body["data"]["journal"],
            json!([{ "narration": "acme sale" }]),
            "{body}"
        );
        node.admin.stop_all().await;
    }

    /// 003 step 4: a change the node refuses changes nothing — no folder, no
    /// temporary folder, nothing stopped: a bad name, `default`, settings
    /// that are not a `ledger.json`, a name already used, a mesh another
    /// ledger is in; removing or restarting a ledger that is not there.
    ///
    /// Bug-catch: skip the conflict check and two ledgers serve one mesh;
    /// leave the temporary folder of a refused add and `ledgersDir` fills
    /// with them.
    #[tokio::test]
    async fn a_change_the_node_refuses_changes_nothing() {
        let node = node().await;
        let mesh = r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "acme-books" } }"#;
        assert_eq!(
            add(&node.application, "acme", Some(mesh)).await["data"]["addLedger"]["served"],
            true
        );
        for (name, settings, expected) in [
            ("default", None, "INVALID_INPUT"),
            ("Acme", None, "INVALID_INPUT"),
            ("beta", Some("[1, 2]"), "INVALID_INPUT"),
            (
                "beta",
                Some(r#"{ "ledgerPath": "/etc/passwd" }"#),
                "INVALID_INPUT",
            ),
            (
                "beta",
                Some(r#"{ "p2p": { "secretKeyPath": "/tmp/key" } }"#),
                "INVALID_INPUT",
            ),
            ("acme", None, "LEDGER_EXISTS"),
            ("beta", Some(mesh), "LEDGER_CONFLICT"),
        ] {
            let body = add(&node.application, name, settings).await;
            assert_eq!(code(&body), Some(expected), "{name} {settings:?}: {body}");
        }
        for (body, expected) in [
            (remove(&node.application, "default").await, "INVALID_INPUT"),
            (remove(&node.application, "beta").await, "NO_SUCH_LEDGER"),
            (restart(&node.application, "beta").await, "NO_SUCH_LEDGER"),
            (restart(&node.application, "default").await, "INVALID_INPUT"),
        ] {
            assert_eq!(code(&body), Some(expected), "{body}");
        }
        let names: Vec<String> = std::fs::read_dir(node.ledgers_directory())
            .expect("ledgersDir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, ["acme"]);
        let (_, body) =
            open_account(&node.application, "/ledgers/acme/graphql", "Assets:Bank").await;
        assert!(body["errors"].is_null(), "acme still served: {body}");
        node.admin.stop_all().await;
    }

    /// 003 step 4: a restart picks up an edited `ledger.json`; one that does
    /// not load, or conflicts with another ledger, is refused before
    /// anything stops — the ledger serves on as it was; and a ledger refused
    /// at boot (or a folder made by hand) is served once its folder is fixed.
    ///
    /// Bug-catch: stop the ledger before loading its new settings and a typo
    /// in `ledger.json` takes it offline.
    #[tokio::test]
    async fn a_restart_picks_up_the_folder_or_keeps_the_ledger_as_it_was() {
        let node = node().await;
        let settings = |mesh: &str| {
            format!(r#"{{ "signing": {{ "enabled": true }}, "p2p": {{ "meshId": "{mesh}" }} }}"#)
        };
        let acme = add(&node.application, "acme", Some(&settings("acme-books"))).await;
        let node_identifier = acme["data"]["addLedger"]["nodeId"].clone();
        add(&node.application, "beta", Some(&settings("beta-books"))).await;
        let file = node.ledgers_directory().join("acme/ledger.json");
        let mesh_of = |configurations: Vec<(String, LedgerConfiguration)>| {
            configurations
                .into_iter()
                .find(|(name, _)| name == "acme")
                .and_then(|(_, configuration)| configuration.peer_to_peer.mesh_identifier)
        };

        std::fs::write(&file, settings("acme-books-2")).expect("edit");
        let restarted = restart(&node.application, "acme").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        assert_eq!(
            restarted["data"]["restartLedger"]["nodeId"], node_identifier,
            "the same key"
        );
        assert_eq!(
            mesh_of(node.ledgers.served_configurations("").await).as_deref(),
            Some("acme-books-2")
        );

        for (edit, expected) in [
            ("{ not json".to_owned(), "INVALID_INPUT"),
            (settings("beta-books"), "LEDGER_CONFLICT"),
        ] {
            std::fs::write(&file, &edit).expect("edit");
            let body = restart(&node.application, "acme").await;
            assert_eq!(code(&body), Some(expected), "{body}");
            let (_, body) = post(
                &node.application,
                "/ledgers/acme/graphql",
                Some(OPERATOR),
                json!({ "query": "{ verify { ok } }" }),
            )
            .await;
            assert_eq!(body["data"]["verify"]["ok"], true, "acme serves on: {body}");
            assert_eq!(
                mesh_of(node.ledgers.served_configurations("").await).as_deref(),
                Some("acme-books-2")
            );
        }

        // Refused at boot, then fixed.
        let gamma = node.ledgers_directory().join("gamma");
        std::fs::create_dir(&gamma).expect("folder");
        std::fs::write(gamma.join("ledger.json"), "{ not json").expect("write");
        node.ledgers
            .insert_failed("gamma", "its ledger.json does not parse".to_owned())
            .await;
        std::fs::write(gamma.join("ledger.json"), "{}").expect("fix");
        let restarted = restart(&node.application, "gamma").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        // Made by hand while the node ran.
        let delta = node.ledgers_directory().join("delta");
        std::fs::create_dir(&delta).expect("folder");
        std::fs::write(delta.join("ledger.json"), "{}").expect("write");
        let restarted = restart(&node.application, "delta").await;
        assert_eq!(
            restarted["data"]["restartLedger"]["served"], true,
            "{restarted}"
        );
        let (_, body) =
            open_account(&node.application, "/ledgers/delta/graphql", "Assets:Bank").await;
        assert!(body["errors"].is_null(), "{body}");
        node.admin.stop_all().await;
    }

    /// 003 step 4: the node endpoint answers the operator key only — a
    /// person's key, even an admin's of one of its ledgers, and no key
    /// at all get 401, as a wrong key does anywhere.
    ///
    /// Bug-catch: route `/node/graphql` without the operator check and a
    /// company's admin can add and remove the other companies' ledgers.
    #[tokio::test]
    async fn the_node_endpoint_is_the_operators_only() {
        let node = node().await;
        // People need a ledger that signs (an access list).
        let signing = r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "acme-books" } }"#;
        add(&node.application, "acme", Some(signing)).await;
        let (_, granted) = post(
            &node.application,
            "/ledgers/acme/graphql",
            Some(OPERATOR),
            json!({ "query": r#"mutation { grantAccess(name: "Ana", role: ADMIN) { key } }"# }),
        )
        .await;
        let person = granted["data"]["grantAccess"]["key"]
            .as_str()
            .unwrap_or_else(|| panic!("a key: {granted}"))
            .to_owned();
        let list = json!({ "query": "{ ledgers { name } }" });
        for key in [Some(person.as_str()), None, Some("not-a-key")] {
            let (status, _) = post(&node.application, "/node/graphql", key, list.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{key:?}");
        }
        let (status, body) = post(&node.application, "/node/graphql", Some(OPERATOR), list).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        node.admin.stop_all().await;
    }

    /// 011 unit 2c: the node endpoint counts the operator key by who it is,
    /// at the per-key budget, and anyone else per address at the per-address
    /// one, before the 401: strangers spending their address's budget leave
    /// the operator's whole at the same address, and the operator's own runs
    /// out at its own count.
    ///
    /// Bug-catch: WU-R42 (the operator key charged by address, so strangers at
    /// its address spend its budget).
    #[tokio::test]
    async fn the_node_endpoint_counts_the_operator_key_on_its_own() {
        let node = node().await;
        let list = json!({ "query": "{ ledgers { name } }" });
        for count in 0..crate::rate_limit::GRAPHQL_RATE_LIMIT {
            let (status, _) = post(&node.application, "/node/graphql", None, list.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "a stranger, {count}");
        }
        let (status, _) = post(&node.application, "/node/graphql", None, list.clone()).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the address's budget"
        );
        for count in 0..crate::rate_limit::GRAPHQL_KEY_RATE_LIMIT {
            let (status, body) = post(
                &node.application,
                "/node/graphql",
                Some(OPERATOR),
                list.clone(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "the operator, {count}: {body}");
        }
        let (status, _) = post(&node.application, "/node/graphql", Some(OPERATOR), list).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the operator's own budget"
        );
        node.admin.stop_all().await;
    }

    /// 010's follow-up: the node endpoint's request line says what ran —
    /// `fields=ledgers` — for a request that names no operation.
    ///
    /// Bug-catch: leave `LogFields` off the node schema (NL-R24) and its
    /// lines say `fields=-` whatever the operator added or removed.
    #[tokio::test]
    async fn the_node_endpoints_line_says_what_ran() {
        let node = node().await;
        let ((status, body), logged) = crate::test_support::capture_logs(
            "info",
            post(
                &node.application,
                "/node/graphql",
                Some(OPERATOR),
                json!({ "query": "{ ledgers { name } }" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            logged.lines().any(|line| line.contains(
                " path=/node/graphql operation=- kind=query fields=ledgers user=operator status=200 "
            )),
            "{logged}"
        );
        node.admin.stop_all().await;
    }

    /// 003 step 4: a change whose request is cut short — a timeout, a closed
    /// connection — still runs to its end: here an add, queued behind another
    /// change, is served once that one finishes though its caller is gone.
    ///
    /// Bug-catch: run the change in the request's own future and a cut-short
    /// request drops it wherever it was — a folder placed and never served,
    /// a ledger stopped and never started again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_change_cut_short_still_runs_to_its_end() {
        let node = node().await;
        let busy = node.admin.busy.lock().await;
        let cut_short = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            add(&node.application, "acme", None),
        )
        .await;
        assert!(cut_short.is_err(), "the add waits for the change before it");
        drop(busy);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !node.ledgers.holds("acme").await {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("acme is added though its caller left");
        let (_, body) =
            open_account(&node.application, "/ledgers/acme/graphql", "Assets:Bank").await;
        assert!(body["errors"].is_null(), "{body}");
        node.admin.stop_all().await;
    }

    /// 005 step 4: a new mesh's settings are a company's own — signing and
    /// P2P on, a fresh `meshId` (a UUID) and topic each time, `relayMode`
    /// `"disabled"` (never a folder's default, n0), no peers yet — on the
    /// lowest port of the range no served ledger has and nothing holds; none
    /// free is refused. They load as a ledger folder's `ledger.json`.
    ///
    /// Bug-catch: leave `relayMode` out and the company's node talks to n0;
    /// take a port another ledger has and the second never binds.
    #[test]
    fn a_new_mesh_is_a_company_of_its_own_on_a_free_port() {
        use std::collections::HashSet;
        let range = super::PortRange::parse("4433-4436").expect("a range");
        let taken: HashSet<u16> = [4433].into();
        let busy = |port: u16| port != 4434;
        let first: Value =
            serde_json::from_str(&super::new_mesh_settings(range, &taken, busy).expect("a port"))
                .expect("JSON");
        assert_eq!(
            first["p2p"]["listenPort"], 4435,
            "past the taken and the busy"
        );
        assert_eq!(first["p2p"]["relayMode"], "disabled");
        assert_eq!(first["p2p"]["enabled"], true);
        assert_eq!(first["signing"]["enabled"], true);
        assert_eq!(first["p2p"]["bootstrapEndpointIds"], json!([]));
        let mesh = first["p2p"]["meshId"].as_str().expect("meshId").to_owned();
        assert!(
            mesh.len() == 36 && mesh.as_bytes()[14] == b'4',
            "a version 4 UUID: {mesh}"
        );
        let second: Value =
            serde_json::from_str(&super::new_mesh_settings(range, &taken, busy).expect("a port"))
                .expect("JSON");
        assert_ne!(
            second["p2p"]["meshId"], first["p2p"]["meshId"],
            "fresh each time"
        );
        assert_ne!(second["p2p"]["swarmTopic"], first["p2p"]["swarmTopic"]);

        let all: HashSet<u16> = (4433..=4436).collect();
        let refused = super::new_mesh_settings(range, &all, |_| true).expect_err("none free");
        assert_eq!(refused.code, "LEDGER_CONFLICT");

        // As a ledger folder's ledger.json, it loads.
        let directory = tempfile::Builder::new()
            .prefix(".test-ledgers-")
            .tempdir_in(".")
            .expect("temp dir");
        std::fs::write(
            directory.path().join("ledger.json"),
            super::new_mesh_settings(range, &taken, busy).expect("a port"),
        )
        .expect("write");
        let configuration = LedgerConfiguration::load_folder(directory.path()).expect("loads");
        assert_eq!(configuration.peer_to_peer.relay_mode, "disabled");
        assert_eq!(configuration.peer_to_peer.listen_port, 4435);
        for bad in ["", "4433", "a-b", "4436-4433", "0-10", "4433-70000"] {
            assert!(super::PortRange::parse(bad).is_err(), "{bad:?}");
        }
    }

    /// 005 step 4: through the node endpoint, a new mesh and settings
    /// together are refused, and a range whose every port is held is refused
    /// with nothing written — the port held here by the test.
    ///
    /// Bug-catch: skip the check that the port is free and the ledger is
    /// added on a port something else holds, and never binds.
    #[tokio::test]
    async fn a_new_mesh_takes_no_port_in_use() {
        let node = node().await;
        let held = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).expect("a port");
        let port = held.local_addr().expect("address").port();
        let both = node_query(
            &node.application,
            "mutation($n: String!, $s: String, $m: String) { addLedger(name: $n, settings: $s, newMeshPorts: $m) { name } }",
            json!({ "n": "acme", "s": "{}", "m": "4433-4532" }),
        )
        .await;
        assert_eq!(code(&both), Some("INVALID_INPUT"), "{both}");
        let full = node_query(
            &node.application,
            "mutation($n: String!, $m: String) { addLedger(name: $n, newMeshPorts: $m) { name } }",
            json!({ "n": "acme", "m": format!("{port}-{port}") }),
        )
        .await;
        assert_eq!(code(&full), Some("LEDGER_CONFLICT"), "{full}");
        assert!(
            !node.ledgers_directory().join("acme").exists(),
            "nothing written"
        );
        drop(held);
        node.admin.stop_all().await;
    }

    /// 005 step 5: invitations, joins and accepts the node refuses change
    /// nothing: no invitation to the config file's ledger, to one it does not
    /// serve, or to one without P2P on a fixed port; no join from a line that
    /// is not an invitation, or to a company whose name is taken here; no
    /// accept of a reply for a ledger this node does not have, or one without
    /// P2P, whose `ledger.json` is left as it was.
    ///
    /// Bug-catch: accept a reply for a ledger without P2P and the accept
    /// goes through, rewriting its `ledger.json` with a peer it cannot use.
    #[tokio::test]
    async fn invitations_and_replies_the_node_refuses_change_nothing() {
        let node = node().await;
        let signing = r#"{ "signing": { "enabled": true }, "p2p": { "meshId": "acme-books" } }"#;
        add(&node.application, "acme", Some(signing)).await;
        let invite = |name: &str| {
            node_query(
                &node.application,
                "mutation($n: String!, $a: String!) { inviteLedger(name: $n, address: $a) }",
                json!({ "n": name, "a": "ledger.example.com" }),
            )
        };
        assert_eq!(code(&invite("default").await), Some("INVALID_INPUT"));
        assert_eq!(code(&invite("nobody").await), Some("NO_SUCH_LEDGER"));
        let no_peer_to_peer = invite("acme").await;
        assert_eq!(
            code(&no_peer_to_peer),
            Some("INVALID_INPUT"),
            "{no_peer_to_peer}"
        );

        let a_line = super::mesh_invite::encode(
            super::INVITE_PREFIX,
            &super::MeshLine {
                swarm_topic: Some("openledger/another".into()),
                format: Some(super::mesh_invite::MeshFormat {
                    wire2: true,
                    idv2: true,
                }),
                ..super::MeshLine::reply(
                    "acme",
                    "another-mesh",
                    iroh::SecretKey::generate().public().to_string(),
                    "a.ledger.example:4433".into(),
                )
            },
        );
        let join = |line: &str| {
            node_query(
                &node.application,
                "mutation($l: String!) { joinLedger(invitation: $l, address: \"b.ledger.example\", newMeshPorts: \"4433-4532\") { reply } }",
                json!({ "l": line }),
            )
        };
        assert_eq!(
            code(&join("not an invitation").await),
            Some("INVALID_INPUT")
        );
        assert_eq!(
            code(&join(&a_line).await),
            Some("LEDGER_EXISTS"),
            "acme is taken here"
        );

        let file = node.ledgers_directory().join("acme/ledger.json");
        let before = std::fs::read_to_string(&file).expect("acme's settings");
        let reply = |ledger: &str| {
            super::mesh_invite::encode(
                super::REPLY_PREFIX,
                &super::MeshLine::reply(
                    ledger,
                    "acme-books",
                    iroh::SecretKey::generate().public().to_string(),
                    "b.ledger.example:4434".into(),
                ),
            )
        };
        let accept = |line: String| {
            node_query(
                &node.application,
                "mutation($r: String!) { acceptLedger(reply: $r) { nodeId } }",
                json!({ "r": line }),
            )
        };
        assert_eq!(code(&accept(reply("nobody")).await), Some("NO_SUCH_LEDGER"));
        assert_eq!(code(&accept(reply("acme")).await), Some("INVALID_INPUT"));
        assert_eq!(code(&accept(a_line.clone()).await), Some("INVALID_INPUT"));
        assert_eq!(
            std::fs::read_to_string(&file).expect("acme's settings"),
            before
        );
        node.admin.stop_all().await;
    }

    /// Review (005 step 5): `accept` writes a ledger's settings only through
    /// files it makes — a link planted where it writes aside is removed, not
    /// followed, so the file it pointed at is untouched — and it refuses a
    /// `ledger.json` that is itself a link, which renaming over it would
    /// replace (the operator's link cut, its target never changed).
    ///
    /// Bug-catch: open the aside file with `create` and `truncate` and a
    /// planted link overwrites whatever it points at with the node's rights;
    /// write text of any length and the company cannot load it again.
    #[tokio::test]
    async fn accept_writes_through_no_link() {
        let directory = tempfile::Builder::new()
            .prefix(".test-ledgers-")
            .tempdir_in(".")
            .expect("temp dir");
        let victim = directory.path().join("victim");
        std::fs::write(&victim, "not to be touched").expect("victim");
        let file = directory.path().join("ledger.json");
        std::fs::write(&file, "{}").expect("settings");
        std::os::unix::fs::symlink(&victim, directory.path().join("ledger.json.writing"))
            .expect("link");
        super::write_settings(&file, "{ \"new\": true }\n").expect("written");
        assert_eq!(
            std::fs::read_to_string(&victim).expect("victim"),
            "not to be touched"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("settings"),
            "{ \"new\": true }\n"
        );
        // 011 unit 15: nor a file the node could not read back.
        let too_long = " ".repeat(1024 * 1024 + 1);
        assert!(super::write_settings(&file, &too_long).is_err());
        assert_eq!(
            std::fs::read_to_string(&file).expect("settings"),
            "{ \"new\": true }\n"
        );

        let node = node().await;
        let folder = node.ledgers_directory().join("linked");
        std::fs::create_dir_all(&folder).expect("folder");
        let target = node.directory.path().join("linked-settings.json");
        // P2P on but signing off: a restart would refuse it before starting.
        let settings = r#"{ "p2p": { "enabled": true, "meshId": "linked-books", "swarmTopic": "openledger/linked" } }"#;
        std::fs::write(&target, settings).expect("target");
        std::os::unix::fs::symlink(&target, folder.join("ledger.json")).expect("link");
        let reply = super::mesh_invite::encode(
            super::REPLY_PREFIX,
            &super::MeshLine::reply(
                "linked",
                "linked-books",
                iroh::SecretKey::generate().public().to_string(),
                "b.ledger.example:4434".into(),
            ),
        );
        let refused = node_query(
            &node.application,
            "mutation($r: String!) { acceptLedger(reply: $r) { nodeId } }",
            json!({ "r": reply }),
        )
        .await;
        assert_eq!(code(&refused), Some("INVALID_INPUT"), "{refused}");
        assert!(
            std::fs::symlink_metadata(folder.join("ledger.json"))
                .expect("still there")
                .file_type()
                .is_symlink(),
            "the operator's link is kept"
        );
        assert_eq!(std::fs::read_to_string(&target).expect("target"), settings);
        node.admin.stop_all().await;
    }

    /// 011 unit 15: the operator names a company's peer and it shows at once,
    /// with no restart, and after one; a peer never heard from is listed, not
    /// connected; its network addresses are an admin's to see. A stranger, a
    /// bad address and a company not here are refused and nothing is written.
    /// Clearing the details gives the settings back as they were.
    ///
    /// Bug-catch: write the file alone and the name waits for a restart; keep
    /// it in memory alone and a restart loses it; give every key the
    /// addresses and a read key learns where the servers listen; name a
    /// stranger and the file fills with peers the company does not have.
    #[tokio::test]
    async fn a_peer_is_named_without_a_restart_and_only_admins_see_its_addresses() {
        use crate::access_control::{Caller, CallerIdentifier, Role};
        const SET: &str = "mutation($c: String!, $p: String!, $n: String, $w: String) { setPeerDetails(name: $c, nodeId: $p, peerName: $n, webAddress: $w) { nodeId name webAddress } }";
        let node = node().await;
        let peer = iroh::SecretKey::generate().public().to_string();
        let mut settings = json!({
            "signing": { "enabled": true },
            "p2p": {
                "enabled": true,
                "meshId": "acme-books",
                "swarmTopic": "openledger/acme-peers",
                "relayMode": json!("disabled"),
                "bootstrapEndpointIds": [peer],
                // Loopback, where nothing listens: the dials go nowhere.
                "peerAddresses": { peer.clone(): ["127.0.0.1:9"] },
            },
        });
        let added = add(&node.application, "acme", Some(&settings.to_string())).await;
        assert_eq!(added["data"]["addLedger"]["served"], true, "{added}");
        let file = node.ledgers_directory().join("acme/ledger.json");
        // A list shared by the mesh's servers holds this one's own id too.
        let own = added["data"]["addLedger"]["nodeId"]
            .as_str()
            .expect("node id")
            .to_owned();
        settings["p2p"]["bootstrapEndpointIds"] = json!([peer, own]);
        std::fs::write(&file, settings.to_string()).expect("edit");
        let on_disk = || -> Value {
            serde_json::from_str(&std::fs::read_to_string(&file).expect("settings")).expect("JSON")
        };
        let peers_for = |role: Role| {
            let ledgers = node.ledgers.clone();
            async move {
                let caller = Caller {
                    who: CallerIdentifier::User("u_0123456789abcdef".to_owned()),
                    role,
                };
                let answer = ledgers
                    .schema_of("acme")
                    .await
                    .expect("served")
                    .execute(
                        async_graphql::Request::new(
                            "{ meshPeers { id name webAddress addresses connected lastHeardFrom } }",
                        )
                        .data(caller),
                    )
                    .await;
                assert!(answer.errors.is_empty(), "{:?}", answer.errors);
                answer.data.into_json().expect("JSON")["meshPeers"].clone()
            }
        };
        let shown = |name: Value, web_address: Value, addresses: Value| {
            json!([{
                "id": peer, "name": name, "webAddress": web_address,
                "addresses": addresses, "connected": false, "lastHeardFrom": null,
            }])
        };
        assert_eq!(
            peers_for(Role::Admin).await,
            shown(Value::Null, Value::Null, json!(["127.0.0.1:9"]))
        );

        let stranger = iroh::SecretKey::generate().public().to_string();
        for (company, identifier, web_address, expected) in [
            ("acme", own.as_str(), "https://b.acme.com", "NO_SUCH_PEER"),
            (
                "acme",
                stranger.as_str(),
                "https://b.acme.com",
                "NO_SUCH_PEER",
            ),
            ("acme", "not-an-id", "https://b.acme.com", "INVALID_INPUT"),
            (
                "acme",
                peer.as_str(),
                "javascript:alert(1)",
                "INVALID_INPUT",
            ),
            (
                "beta",
                peer.as_str(),
                "https://b.acme.com",
                "NO_SUCH_LEDGER",
            ),
            (
                "default",
                peer.as_str(),
                "https://b.acme.com",
                "INVALID_INPUT",
            ),
        ] {
            let body = node_query(
                &node.application,
                SET,
                json!({ "c": company, "p": identifier, "n": "B", "w": web_address }),
            )
            .await;
            assert_eq!(
                code(&body),
                Some(expected),
                "{company} {identifier}: {body}"
            );
        }
        assert_eq!(on_disk(), settings, "a refusal writes nothing");

        let set = node_query(
            &node.application,
            SET,
            json!({ "c": "acme", "p": peer, "n": " Miami office ", "w": "https://b.acme.com/" }),
        )
        .await;
        assert_eq!(
            set["data"]["setPeerDetails"],
            json!({ "nodeId": peer, "name": "Miami office", "webAddress": "https://b.acme.com" }),
            "{set}"
        );
        for restarted in [false, true] {
            if restarted {
                let body = restart(&node.application, "acme").await;
                assert_eq!(body["data"]["restartLedger"]["served"], true, "{body}");
            }
            for (role, addresses) in [
                (Role::Read, json!([])),
                (Role::Write, json!([])),
                (Role::Admin, json!(["127.0.0.1:9"])),
            ] {
                assert_eq!(
                    peers_for(role).await,
                    shown(
                        json!("Miami office"),
                        json!("https://b.acme.com"),
                        addresses
                    ),
                    "{role}, restarted: {restarted}"
                );
            }
        }

        let cleared = node_query(&node.application, SET, json!({ "c": "acme", "p": peer })).await;
        assert!(cleared["errors"].is_null(), "{cleared}");
        assert_eq!(
            peers_for(Role::Read).await,
            shown(Value::Null, Value::Null, json!([]))
        );
        assert_eq!(on_disk(), settings, "no trace left for 0.9.0 to refuse");
        node.admin.stop_all().await;
    }

    /// Review (005 step 4): a ledger that is down still has its port — one
    /// copied in by hand and never started, one whose `ledger.json` the node
    /// refuses — so a new mesh never takes it: they would conflict at the
    /// next boot, and one or neither would be served.
    ///
    /// Bug-catch: count only the served ledgers' ports and a new company is
    /// given the port of a company that is down.
    #[tokio::test]
    async fn a_new_mesh_takes_no_port_a_ledger_that_is_down_has() {
        let node = node().await;
        let folder = |name: &str, settings: &str| {
            let directory = node.ledgers_directory().join(name);
            std::fs::create_dir_all(&directory).expect("folder");
            std::fs::write(directory.join("ledger.json"), settings).expect("ledger.json");
        };
        folder(
            "copied",
            r#"{ "signing": { "enabled": true }, "p2p": { "enabled": true, "meshId": "copied-books", "swarmTopic": "openledger/copied", "listenPort": 4500, "relayMode": "disabled" } }"#,
        );
        folder(
            "refused",
            r#"{ "p2p": { "listenPort": 4501, "notASetting": true } }"#,
        );
        let taken = node.admin.taken_ports().await;
        assert!(
            taken.contains(&4500) && taken.contains(&4501),
            "every folder's port: {taken:?}"
        );
        let full = node_query(
            &node.application,
            "mutation($n: String!, $m: String) { addLedger(name: $n, newMeshPorts: $m) { name } }",
            json!({ "n": "gamma", "m": "4500-4501" }),
        )
        .await;
        assert_eq!(code(&full), Some("LEDGER_CONFLICT"), "{full}");
        node.admin.stop_all().await;
    }

    /// 003 step 4: a removal waits for the requests the ledger is serving —
    /// none is left to write after its stop — while every other ledger
    /// answers as usual, and no new request reaches the one going.
    ///
    /// Bug-catch: hand the ledger back without waiting and a request in
    /// flight writes after the stop; hold the registry while waiting and
    /// every ledger stops answering during a removal.
    #[tokio::test]
    async fn a_removal_waits_for_requests_in_flight_and_no_one_else() {
        let node = node().await;
        add(&node.application, "acme", None).await;
        let in_flight = node.ledgers.slot_for_test("acme").await;
        let removing = {
            let application = node.application.clone();
            tokio::spawn(async move { remove(&application, "acme").await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !removing.is_finished(),
            "it waits for the request in flight"
        );
        let (_, body) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            open_account(&node.application, "/graphql", "Assets:Bank"),
        )
        .await
        .expect("the others answer while it waits");
        assert!(body["errors"].is_null(), "the others answer: {body}");
        let (status, _) =
            open_account(&node.application, "/ledgers/acme/graphql", "Assets:Bank").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "no new request reaches it");
        drop(in_flight);
        let removed = tokio::time::timeout(std::time::Duration::from_secs(10), removing)
            .await
            .expect("the removal finishes once the request has")
            .expect("joined");
        assert!(
            removed["data"]["removeLedger"]["movedTo"].is_string(),
            "{removed}"
        );
        node.admin.stop_all().await;
    }

    // ── 011 unit 14: compressed answers ────────────────────────────────────

    /// `body` posted to `path` with `key`, asking for `accept_encoding` (or
    /// for nothing): the status, the headers and the bytes as sent.
    async fn send_accepting(
        application: &Router,
        path: &str,
        key: Option<&str>,
        body: &Value,
        accept_encoding: Option<&str>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut request = Request::builder()
            .method(if body.is_null() { "GET" } else { "POST" })
            .uri(path)
            .header("host", "127.0.0.1")
            .header("content-type", "application/json");
        if let Some(key) = key {
            request = request.header("x-api-key", key);
        }
        if let Some(encoding) = accept_encoding {
            request = request.header("accept-encoding", encoding);
        }
        let request_body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let response = application
            .clone()
            .oneshot(request.body(request_body).expect("request"))
            .await
            .expect("response");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (status, headers, bytes.to_vec())
    }

    /// `bytes` decoded from `encoding`.
    fn decoded(encoding: &str, bytes: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut plain = Vec::new();
        match encoding {
            "gzip" => {
                flate2::read::GzDecoder::new(bytes)
                    .read_to_end(&mut plain)
                    .expect("gzip");
            }
            "br" => {
                brotli::Decompressor::new(bytes, 4096)
                    .read_to_end(&mut plain)
                    .expect("brotli");
            }
            other => panic!("no decoder for {other}"),
        }
        plain
    }

    /// The same field asked `times` times under aliases: an answer as large
    /// as a test needs.
    fn repeated(field: &str, times: usize) -> Value {
        let fields: Vec<String> = (0..times)
            .map(|index| format!("a{index}: {field}"))
            .collect();
        json!({ "query": format!("{{ {} }}", fields.join(" ")) })
    }

    /// 011 unit 14 (the UI's api-gaps item 14): an answer of 1 KiB or more
    /// on each GraphQL route — the default ledger's, a company's, the node
    /// endpoint's — comes compressed to a client that asks, gzip or brotli,
    /// smaller, with `Vary: Accept-Encoding`, and decodes to exactly the
    /// answer a client asking for nothing gets.
    ///
    /// Bug-catch: WU-R112 (the companies' routes uncompressed), WU-R113 (the
    /// node endpoint uncompressed).
    #[tokio::test]
    async fn a_large_answer_comes_compressed_to_a_client_that_asks() {
        let node = node().await;
        let added = add(&node.application, "acme", None).await;
        assert!(added["errors"].is_null(), "{added}");
        let company = repeated("me { allowedFields }", 6);
        for (path, request) in [
            ("/graphql", &company),
            ("/ledgers/acme/graphql", &company),
            (
                "/node/graphql",
                &repeated("ledgers { name label nodeId }", 20),
            ),
        ] {
            let (status, headers, plain) =
                send_accepting(&node.application, path, Some(OPERATOR), request, None).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert!(
                headers.get("content-encoding").is_none(),
                "{path}: none asked"
            );
            let answer: Value = serde_json::from_slice(&plain).expect("json");
            assert!(answer["errors"].is_null(), "{path}: {answer}");
            assert!(
                plain.len() >= usize::from(crate::COMPRESSION_MINIMUM_BYTES),
                "{path}: a large answer ({} bytes)",
                plain.len()
            );
            for encoding in ["gzip", "br"] {
                let (status, headers, sent) = send_accepting(
                    &node.application,
                    path,
                    Some(OPERATOR),
                    request,
                    Some(encoding),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "{path} {encoding}");
                assert_eq!(
                    headers
                        .get("content-encoding")
                        .map(|value| value.as_bytes()),
                    Some(encoding.as_bytes()),
                    "{path}: {encoding}"
                );
                assert!(
                    headers.get_all("vary").iter().any(|value| value
                        .to_str()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains("accept-encoding")),
                    "{path}: Vary: Accept-Encoding"
                );
                assert!(sent.len() < plain.len(), "{path} {encoding}: smaller");
                assert_eq!(
                    decoded(encoding, &sent),
                    plain,
                    "{path} {encoding}: the same answer"
                );
            }
        }
        node.admin.stop_all().await;
    }

    /// 011 unit 14: an answer under 1 KiB stays plain even to a client
    /// that asks for compression: there compression would only cost time.
    /// `/health`, a few bytes, is plain by that threshold too (and has no
    /// compression layer of its own).
    ///
    /// Bug-catch: WU-R114 (every answer compressed, however small).
    #[tokio::test]
    async fn a_small_answer_and_health_stay_plain() {
        let node = node().await;
        // The same few bytes sixteen times: a size that doesn't grow with
        // the API, as `allowedFields` does with each field added.
        let roles: String = (0..16)
            .map(|alias| format!("a{alias}: me {{ role }} "))
            .collect();
        let small = json!({ "query": format!("{{ {roles} }}") });
        let (status, headers, plain) = send_accepting(
            &node.application,
            "/graphql",
            Some(OPERATOR),
            &small,
            Some("gzip, br"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(headers.get("content-encoding").is_none(), "small answer");
        assert!(plain.len() < usize::from(crate::COMPRESSION_MINIMUM_BYTES));
        // Well over tower-http's own floor of 32 bytes, so WU-R114 (no
        // threshold of ours) compresses it.
        assert!(plain.len() >= 256, "{} bytes", plain.len());
        let answer: Value = serde_json::from_slice(&plain).expect("plain JSON");
        assert_eq!(answer["data"]["a15"]["role"], "OPERATOR", "{answer}");
        let (status, headers, _) = send_accepting(
            &node.application,
            "/health",
            None,
            &Value::Null,
            Some("gzip, br"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(headers.get("content-encoding").is_none(), "/health");
        node.admin.stop_all().await;
    }
}
