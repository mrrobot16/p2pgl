//! Starting a company's books over (`docs/build-log/015-start-over`).
//!
//! A company's **books** are the files of one history: its `ledger.bean` (and
//! journal), its bank inbox, and its identity in that mesh (`iroh.secret`).
//! Starting over moves them, with the `ledger.json` of the time, into
//! `archives/<id>/` in the company's folder, gives the company a new mesh and
//! a new identity, and starts it on empty books, to which this server writes
//! what the company keeps: its people (their user ids and key hashes, so
//! every key keeps working), its label and its fiscal year start.
//!
//! One file drives it, `start-over.json`, written before anything moves:
//!
//! 1. **archiving** — the books are moved into `archives/.<id>.partial/`, then
//!    that folder is renamed to `archives/<id>/`, and the new `ledger.json`
//!    written ([`finish_files`]). Run again, each step finds its work done or
//!    does it, so a crash anywhere is finished at the next start: the
//!    operator asked for it, and one way forward is safer than two.
//! 2. **writing** — the company starts, and before anything is served,
//!    [`write_kept`] writes what it keeps, in one commit, and removes the
//!    file. A grant already written is not written again.
//!
//! A **restore** (unit 2) is the same with `restore` in the file: once the
//! current books are archived, that archive's books are put back where they
//! were ([`put_back`]), with its mesh in the settings ([`restored_settings`]),
//! and the writing gives them the company's people as they are now — anyone
//! the books hold who isn't one of them is revoked.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledger::model::Metadata;
use ledger::service::LedgerService;
use security::signing::{SignableMessage, SignatureProvider};
use serde::{Deserialize, Serialize};

use crate::access_list::AccessList;
use crate::graphql::SharedLedger;
use crate::ledger_commit::{acquire_write_permit, commit_pending, prepare_or_recover};

/// Where a company's archives are, in its folder.
pub(crate) const ARCHIVES_FOLDER: &str = "archives";
/// The file that drives a start-over (module doc).
pub(crate) const MARKER_FILE: &str = "start-over.json";
/// What an archive is: in each archive's folder.
const ARCHIVE_FILE: &str = "archive.json";
/// The bank inbox, the statements' rows (017 unit 5a) and the node key: the
/// books' besides the ledger files.
const NODE_KEY_FILE: &str = "iroh.secret";
const BOOK_FILES: [&str; 3] = [
    crate::bank_inbox::BANK_INBOX_FILE,
    crate::bank_inbox::STATEMENT_INBOX_FILE,
    NODE_KEY_FILE,
];

/// What the company keeps, read from the books before they move.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Kept {
    pub people: Vec<KeptPerson>,
    pub label: Option<String>,
    pub fiscal_year_start: Option<String>,
    /// The accounts kept (unit 3, `KEEP_ACCOUNTS`): none otherwise, and none
    /// on a restore, whose books have their own.
    #[serde(default)]
    pub accounts: Vec<KeptAccount>,
    /// The UI's records that are company settings ([`KEPT_RECORD_TYPES`]),
    /// in the order the UI lists them.
    #[serde(default)]
    pub records: Vec<KeptRecord>,
}

/// The UI's record types that are company settings, kept with every option
/// (unit 3, from the UI session, 2026-12-14): its dimensions and their
/// values. Reconciliations, cleared marks and recurring occurrences are tied
/// to old entries and stay in the archive.
pub(crate) const KEPT_RECORD_TYPES: [&str; 2] = ["ui-dimension", "ui-dimension-value"];

/// An account kept as it is: one `open` on the date of its earliest, with
/// the currencies of them all (empty: any) and its current metadata.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeptAccount {
    pub account: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    pub currencies: Vec<String>,
    pub metadata: Metadata,
}

/// One of the UI's records kept: written again as it was — its date, type,
/// description, `ui-` keys and who wrote it — with a fresh `record` nonce.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeptRecord {
    pub record_type: String,
    pub description: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// Its `ui-` keys, and `by`.
    pub fields: Metadata,
}

/// One person's current grant. No `Debug`: it holds a key's hash.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeptPerson {
    pub user: String,
    pub name: String,
    pub role: String,
    pub key_sha256: String,
    pub expires: Option<String>,
}

/// What an archive is (`archive.json`), and what `ledgerArchives` lists.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArchiveInformation {
    /// How the books were archived: by a start-over, its option
    /// (`clean-slate`, `keep-accounts`, `fetch-again` or
    /// `drop-bank-accounts`), or `restore` for the books an archive's
    /// restore replaced.
    pub kind: String,
    /// When, in UTC (RFC 3339).
    pub at: String,
    /// This server's node id in those books' mesh, if it had one.
    #[serde(rename = "nodeId")]
    pub node_identifier: Option<String>,
    /// Those books' mesh.
    #[serde(rename = "meshId")]
    pub mesh_identifier: Option<String>,
    /// Who archived them: `operator` (unit 2; none in unit 1's archives).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// What the books held (unit 2; worked out once for unit 1's archives,
    /// [`fill_counts`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<ArchiveCounts>,
}

/// What archived books hold, as they stood when archived.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct ArchiveCounts {
    /// Entries as they are now (014: an edited entry counts once).
    pub entries: u32,
    /// Accounts open.
    pub accounts: u32,
    /// People with access.
    pub people: u32,
    /// This server's bank connections (unit 4; 0 in older archives).
    #[serde(default)]
    pub banks: u32,
}

/// An archive's bank connections as they were (unit 4): their accounts,
/// what each was mapped to and from when, never a token. In the archive's
/// folder, node-private, as the bank inbox is.
pub(crate) const BANKS_FILE: &str = "banks.json";

/// What happens to the company's bank connections across a start-over or a
/// restore (unit 4).
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Banks {
    /// This server's connections as they were: the archive's `banks.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archived: Vec<crate::plaid::BankConnection>,
    /// Each remaining connection's sync cursors forgotten once the books are
    /// written (`FETCH_AGAIN`, a restore): the next fetch starts from the
    /// bank's history, and what the books or inbox hold is skipped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forget_cursors: bool,
    /// A restore: the archive's connections, whose mappings go back onto
    /// those the company still has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mappings: Vec<crate::plaid::BankConnection>,
}

/// What `service`'s books hold, people folded as `admin_nodes` says.
pub(crate) fn count(
    service: &LedgerService,
    admin_nodes: Option<&HashSet<String>>,
) -> ArchiveCounts {
    let directives = service.current_directives();
    let entries = directives
        .iter()
        .filter(|directive| matches!(directive, ledger::model::Directive::Transaction(_)))
        .count();
    let accounts = directives
        .iter()
        .filter_map(|directive| match directive {
            ledger::model::Directive::Open(open) => Some(open.account.as_str()),
            _ => None,
        })
        .filter(|account| service.accounts().is_open(account))
        .collect::<HashSet<_>>()
        .len();
    let people = AccessList::fold(service.dag().access_records(), admin_nodes)
        .users
        .len();
    let small = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    ArchiveCounts {
        entries: small(entries),
        accounts: small(accounts),
        people: small(people),
        banks: 0,
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Archiving,
    Writing,
}

/// `start-over.json`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    version: u32,
    phase: Phase,
    /// The archive's id: its folder's name in `archives/`.
    archive: String,
    archive_information: ArchiveInformation,
    /// The new books' `ledger.json`.
    settings: String,
    kept: Kept,
    /// A restore: the archive whose books are put back once the current
    /// ones are archived (unit 2). None: a start-over, on empty books.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restore: Option<String>,
    /// The company's bank connections (unit 4).
    #[serde(default)]
    banks: Banks,
}

/// What `ledger` keeps across a start-over: every person on the access list
/// as `admin_nodes` folds it (current grants only: a revoked id stays
/// revoked by not being written), the label, the fiscal year start.
pub(crate) fn read_kept(service: &LedgerService, admin_nodes: Option<&HashSet<String>>) -> Kept {
    let dag = service.dag();
    let list = AccessList::fold(dag.access_records(), admin_nodes);
    Kept {
        people: list
            .users
            .into_iter()
            .map(|(user, entry)| KeptPerson {
                user,
                name: entry.name,
                role: entry.role.to_string(),
                key_sha256: entry.key_sha256,
                expires: entry
                    .expires
                    .map(|last| last.format("%Y-%m-%d").to_string()),
            })
            .collect(),
        label: crate::company_label::current(dag.label_records()),
        fiscal_year_start: crate::fiscal_year::current(dag.fiscal_year_records()),
        accounts: Vec::new(),
        records: read_records(service),
    }
}

/// The UI's records of [`KEPT_RECORD_TYPES`] in `service`'s books, in the
/// order `records(type:)` lists them: lamport, then content id.
fn read_records(service: &LedgerService) -> Vec<KeptRecord> {
    let mut found: Vec<(u64, &str, &ledger::model::Event)> = service
        .dag()
        .ui_records()
        .filter_map(|(identifier, directive)| match directive {
            ledger::model::Directive::Event(event)
                if KEPT_RECORD_TYPES.contains(&event.event_type.as_str()) =>
            {
                let lamport = event
                    .metadata
                    .get("openledger-lamport")
                    .and_then(|lamport| lamport.parse().ok())
                    .unwrap_or(0);
                Some((lamport, identifier, event))
            }
            _ => None,
        })
        .collect();
    found.sort_by(|first, second| (first.0, first.1).cmp(&(second.0, second.1)));
    found
        .into_iter()
        .map(|(_, _, event)| KeptRecord {
            record_type: event.event_type.clone(),
            description: event.description.clone(),
            date: event.date.format("%Y-%m-%d").to_string(),
            fields: event
                .metadata
                .iter()
                .filter(|(key, _)| {
                    key.starts_with(ledger::ui_record::UI_RECORD_PREFIX) || key.as_str() == "by"
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        })
        .collect()
}

/// The accounts open in `service`'s books, each as one `open`: dated its
/// earliest, with the currencies of all its `open`s (empty: any), and its
/// current metadata (`account_metadata::current`) but for the keys the node
/// writes itself, `entered-by` among them. A closed account stays in the
/// archive.
pub(crate) fn read_accounts(service: &LedgerService) -> Vec<KeptAccount> {
    let accounts = service.accounts();
    let metadata = crate::account_metadata::current(service.dag().account_metadata_records());
    let names: std::collections::BTreeSet<&str> = service
        .current_directives()
        .into_iter()
        .filter_map(|directive| match directive {
            ledger::model::Directive::Open(open) => Some(open.account.as_str()),
            _ => None,
        })
        .filter(|account| accounts.is_open(account))
        .collect();
    names
        .into_iter()
        .filter_map(|account| {
            let (date, _) = accounts.first_opening(account)?;
            let mut currencies = accounts.currencies(account).unwrap_or_default();
            currencies.sort();
            let fields: Metadata = metadata
                .get(account)
                .into_iter()
                .flatten()
                .filter(|(key, _)| !ledger::access_record::is_node_key(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            Some(KeptAccount {
                account: account.to_owned(),
                date: date.format("%Y-%m-%d").to_string(),
                currencies,
                metadata: fields,
            })
        })
        .collect()
}

/// Whether each account and record in `kept` can be written into the new
/// books as [`write_kept`] writes it — one `open` per account, one event per
/// record, stamped as `service` stamps — held to the size rules every write
/// is. An account's metadata is the sum of all its records and its
/// currencies those of all its `open`s, so one `open` can be over a limit
/// that none of them was; written, it would be refused, and the company
/// would stay unserved until the marker was taken away by hand. Checked
/// before anything moves, so a refusal changes nothing.
pub(crate) fn check_kept(service: &LedgerService, kept: &Kept) -> Result<(), String> {
    let stamps_format = service.stamps_format();
    let fits = |directive: &ledger::model::Directive| {
        ledger::service::validate_body_strings(directive)?;
        ledger::service::enforce_resource_limits_as_stamped(directive, stamps_format)?;
        ledger::service::enforce_economic_bean_limit(directive)
    };
    let day = |text: &str| {
        chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map_err(|error| format!("a kept date, {text}: {error}"))
    };
    for account in &kept.accounts {
        let open = ledger::model::Directive::Open(ledger::model::Open {
            date: day(&account.date)?,
            account: account.account.clone(),
            currencies: account.currencies.clone(),
            metadata: account.metadata.clone(),
        });
        fits(&open).map_err(|error| {
            format!(
                "account {} can't be opened again in one `open` ({error}); start over with \
                 CLEAN_SLATE, or take keys off the account first",
                account.account
            )
        })?;
    }
    for record in &kept.records {
        let mut fields = record.fields.clone();
        fields.insert(
            ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
            crate::access_list::new_record_nonce(),
        );
        let event = ledger::model::Directive::Event(ledger::model::Event {
            date: day(&record.date)?,
            event_type: record.record_type.clone(),
            description: record.description.clone(),
            metadata: fields,
        });
        fits(&event).map_err(|error| {
            format!(
                "the app's {} record \"{}\" can't be written again ({error})",
                record.record_type, record.description
            )
        })?;
    }
    Ok(())
}

/// The new books' `ledger.json`, from the current one (`text`): a new mesh —
/// a new `meshId` and `swarmTopic`, no peers, no `joinFrom`, no
/// `peerAddresses` or `peerDetails`, and no `auth.adminNodes`, which named
/// the old mesh's servers. Everything else stays: the port the firewall
/// opened, the relay, signing, Plaid. A custom relay left with neither a
/// relay URL nor peers' addresses reaches no one, so it becomes direct.
pub(crate) fn new_books_settings(text: &str) -> Result<String, String> {
    let mut value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
        format!(
            "the company's {} does not read: {error}",
            crate::config::LEDGER_FILE
        )
    })?;
    let settings = value.as_object_mut().ok_or_else(|| {
        format!(
            "the company's {} is not an object",
            crate::config::LEDGER_FILE
        )
    })?;
    let signs = settings
        .get("signing")
        .and_then(|signing| signing.get("enabled"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if let Some(serde_json::Value::Object(authentication)) = settings.get_mut("auth") {
        authentication.remove("adminNodes");
    }
    if signs || settings.contains_key("p2p") {
        let peer_to_peer = settings
            .entry("p2p")
            .or_insert_with(|| serde_json::json!({}));
        let peer_to_peer = peer_to_peer
            .as_object_mut()
            .ok_or("the company's p2p settings are not an object")?;
        peer_to_peer.insert(
            "meshId".to_owned(),
            serde_json::Value::String(crate::ledger_admin::uuid_version_four()),
        );
        peer_to_peer.insert(
            "swarmTopic".to_owned(),
            serde_json::Value::String(format!(
                "openledger/{}",
                crate::ledger_admin::uuid_version_four()
            )),
        );
        peer_to_peer.insert("bootstrapEndpointIds".to_owned(), serde_json::json!([]));
        for gone in ["joinFrom", "peerAddresses", "peerDetails"] {
            peer_to_peer.remove(gone);
        }
        let custom = peer_to_peer
            .get("relayMode")
            .and_then(serde_json::Value::as_str)
            == Some("custom");
        if custom && !peer_to_peer.contains_key("relayUrl") {
            peer_to_peer.insert(
                "relayMode".to_owned(),
                serde_json::Value::String("disabled".to_owned()),
            );
        }
    }
    Ok(serde_json::to_string_pretty(&value).expect("JSON") + "\n")
}

/// A new archive id in `folder`: `<UTC time>-<kind>`, `-2`, `-3`… after it
/// when taken.
pub(crate) fn new_archive_identifier(
    folder: &Path,
    kind: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> String {
    let archives = folder.join(ARCHIVES_FOLDER);
    let base = format!("{}-{kind}", at.format("%Y%m%dT%H%M%SZ"));
    let mut identifier = base.clone();
    let mut next = 2;
    while archives.join(&identifier).symlink_metadata().is_ok()
        || archives
            .join(format!(".{identifier}.partial"))
            .symlink_metadata()
            .is_ok()
    {
        identifier = format!("{base}-{next}");
        next += 1;
    }
    identifier
}

/// Begin starting `folder`'s books over — or, with `restore`, putting that
/// archive's books back: write `start-over.json`, then [`finish_files`]. The
/// company must be stopped.
pub(crate) fn begin(
    folder: &Path,
    archive: &str,
    archive_information: ArchiveInformation,
    settings: String,
    kept: Kept,
    restore: Option<&str>,
    banks: Banks,
) -> Result<(), String> {
    let marker = Marker {
        version: 1,
        phase: Phase::Archiving,
        archive: archive.to_owned(),
        archive_information,
        settings,
        kept,
        restore: restore.map(str::to_owned),
        banks,
    };
    write_marker(folder, &marker)?;
    finish_files(folder)
}

/// Finish the file side of a start-over in `folder`, if one is under way:
/// the books archived, the new `ledger.json` written, the marker moved on to
/// writing. Nothing to do without a marker. Run before the company's settings
/// are read, at boot and at a restart.
pub(crate) fn finish_files(folder: &Path) -> Result<(), String> {
    let Some(mut marker) = read_marker(folder)? else {
        return Ok(());
    };
    if marker.phase != Phase::Archiving {
        return Ok(());
    }
    let failed =
        |what: &str, error: std::io::Error| format!("starting the books over: {what}: {error}");
    let archives = folder.join(ARCHIVES_FOLDER);
    let archive = archives.join(&marker.archive);
    if archive.symlink_metadata().is_err() {
        create_private_folder(&archives).map_err(|error| failed("the archives folder", error))?;
        let partial = archives.join(format!(".{}.partial", marker.archive));
        create_private_folder(&partial).map_err(|error| failed("the archive", error))?;
        for name in book_files(folder).map_err(|error| failed("listing the books", error))? {
            let target = partial.join(&name);
            if target.symlink_metadata().is_ok() {
                return Err(format!(
                    "starting the books over: {} is both in the company's folder and in the archive under way; one must be moved by hand",
                    name
                ));
            }
            std::fs::rename(folder.join(&name), target)
                .map_err(|error| failed(&format!("moving {name}"), error))?;
        }
        // Copied again on every run, whole or not at all: until the archive is
        // placed, the folder's `ledger.json` is still the old one, and a copy
        // cut short by a crash must not be what a restore reads.
        std::fs::read_to_string(folder.join(crate::config::LEDGER_FILE))
            .and_then(|old| {
                crate::ledger_admin::write_settings(&partial.join(crate::config::LEDGER_FILE), &old)
            })
            .map_err(|error| failed("copying the settings", error))?;
        let information =
            serde_json::to_string_pretty(&marker.archive_information).expect("JSON") + "\n";
        crate::ledger_admin::write_settings(&partial.join(ARCHIVE_FILE), &information)
            .map_err(|error| failed("describing the archive", error))?;
        if !marker.banks.archived.is_empty() {
            let banks = serde_json::to_string_pretty(&marker.banks.archived).expect("JSON") + "\n";
            crate::ledger_admin::write_settings(&partial.join(BANKS_FILE), &banks)
                .map_err(|error| failed("keeping the bank mappings", error))?;
        }

        std::fs::File::open(&partial)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| failed("syncing the archive", error))?;
        std::fs::rename(&partial, &archive)
            .map_err(|error| failed("placing the archive", error))?;
        synchronize_folder(&archives)
            .map_err(|error| failed("syncing the archives folder", error))?;
        synchronize_folder(folder)
            .map_err(|error| failed("syncing the company's folder", error))?;
    }
    // A restore: the archive's books go where the current ones were.
    if let Some(restored) = &marker.restore {
        put_back(folder, &archives.join(restored))?;
    }
    crate::ledger_admin::write_settings(&folder.join(crate::config::LEDGER_FILE), &marker.settings)
        .map_err(|error| failed("writing the new settings", error))?;
    // The new books are a new identity: a company that had a node key gets a
    // new one now, as `addLedger` makes one, so a company that signs without
    // replicating can start (a missing key is an operator error there). A run
    // after a crash finds the key this one made. A restore put the archive's
    // key back; one is made only when the archive had none.
    if archive.join(NODE_KEY_FILE).symlink_metadata().is_ok()
        && folder.join(NODE_KEY_FILE).symlink_metadata().is_err()
    {
        crate::p2p_service::load_or_create_secret_key(&folder.join(NODE_KEY_FILE)).map_err(
            |error| format!("starting the books over: making the new node key: {error}"),
        )?;
    }
    marker.phase = Phase::Writing;
    write_marker(folder, &marker)
}

/// Write what the company keeps into the books started over or put back at
/// `ledger_path`, as this server, in one commit, and end the start-over or
/// restore (the marker removed). Nothing to do without one. Called as the
/// company starts, before anything is served, with the books' own
/// `admin_nodes`: a person written again keeps their user id and key hash,
/// so their key works on these books; anyone the books hold who isn't kept
/// is revoked — on a restore, someone removed since the start-over, whose
/// key must not work again (on books started over there is no one else).
/// Then the accounts kept, each opened on its earliest date (unit 3), and
/// the UI's records that are company settings, in their order; one the books
/// already hold as it is isn't written twice. Last, the company's bank
/// connections through `plaid` (unit 4): a restore's mappings put back, a
/// mapping to an account the books don't have open cleared, and the sync
/// cursors forgotten when asked. All of it can run twice.
pub(crate) async fn write_kept(
    ledger_path: &Path,
    ledger: &SharedLedger,
    signer: &Arc<dyn SignatureProvider>,
    admin_nodes: Option<&HashSet<String>>,
    plaid: Option<&crate::plaid::PlaidService>,
) -> Result<(), String> {
    let Some(folder) = ledger_path.parent() else {
        return Ok(());
    };
    let Some(marker) = read_marker(folder)? else {
        return Ok(());
    };
    if marker.phase != Phase::Writing {
        return Err(
            "a start-over's books are not archived yet; restart the company to finish it"
                .to_owned(),
        );
    }
    let today = chrono::Utc::now().date_naive();
    let sign = |identifier: &str, parents: &str, lamport: &str| {
        signer.sign(&SignableMessage {
            content_identifier: identifier,
            is_transaction: false,
            parents,
            lamport,
        })
    };
    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let written = read_kept(&service, admin_nodes);
    let record = |fields: &mut Metadata| {
        fields.insert("by".to_owned(), "operator".to_owned());
        fields.insert(
            ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
            crate::access_list::new_record_nonce(),
        );
    };
    for person in &marker.kept.people {
        if written.people.contains(person) {
            continue;
        }
        let mut fields = Metadata::new();
        fields.insert("user".to_owned(), person.user.clone());
        fields.insert("name".to_owned(), person.name.clone());
        fields.insert("role".to_owned(), person.role.clone());
        fields.insert("key-sha256".to_owned(), person.key_sha256.clone());
        if let Some(last) = &person.expires {
            fields.insert("expires".to_owned(), last.clone());
        }
        record(&mut fields);
        service
            .record_access_event_staged(today, "grant", fields, sign)
            .map_err(|error| format!("writing {}'s access again: {error}", person.user))?;
    }
    let kept_users: HashSet<&str> = marker
        .kept
        .people
        .iter()
        .map(|person| person.user.as_str())
        .collect();
    for person in written
        .people
        .iter()
        .filter(|person| !kept_users.contains(person.user.as_str()))
    {
        let mut fields = Metadata::new();
        fields.insert("user".to_owned(), person.user.clone());
        record(&mut fields);
        service
            .record_access_event_staged(today, "revoke", fields, sign)
            .map_err(|error| format!("revoking {}: {error}", person.user))?;
    }
    if let Some(label) = marker
        .kept
        .label
        .as_deref()
        .filter(|label| written.label.as_deref() != Some(label))
    {
        let mut fields = Metadata::new();
        record(&mut fields);
        service
            .record_label_event_staged(today, label, fields, sign)
            .map_err(|error| format!("writing the label again: {error}"))?;
    }
    if let Some(start) = marker
        .kept
        .fiscal_year_start
        .as_deref()
        .filter(|start| written.fiscal_year_start.as_deref() != Some(start))
    {
        let mut fields = Metadata::new();
        record(&mut fields);
        service
            .record_fiscal_year_event_staged(today, start, fields, sign)
            .map_err(|error| format!("writing the fiscal year start again: {error}"))?;
    }
    let day = |text: &str| {
        chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .map_err(|error| format!("a kept date, {text}: {error}"))
    };
    for account in &marker.kept.accounts {
        if service.accounts().is_open(&account.account) {
            continue;
        }
        service
            .open_account_staged_by(
                account.account.clone(),
                day(&account.date)?,
                account.currencies.clone(),
                account.metadata.clone(),
                // Kept as it was: no time, as the books are put in place.
                ledger::service::Entered::default(),
                sign,
            )
            .map_err(|error| format!("opening {} again: {error}", account.account))?;
    }
    // A record the books already hold as it is — on a restore, the
    // archive's own; after a crash, one this wrote — isn't written twice.
    let mut held = written.records;
    for kept in &marker.kept.records {
        if let Some(position) = held.iter().position(|record| record == kept) {
            held.remove(position);
            continue;
        }
        let mut fields = kept.fields.clone();
        fields.insert(
            ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
            crate::access_list::new_record_nonce(),
        );
        service
            .record_ui_event_staged(
                day(&kept.date)?,
                &kept.record_type,
                &kept.description,
                fields,
                sign,
            )
            .map_err(|error| format!("writing a {} record again: {error}", kept.record_type))?;
    }
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(|error| format!("writing what the company keeps: {error}"))?;
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(|error| format!("writing what the company keeps: {error}"))?;
    let bank_work = marker.banks.forget_cursors || !marker.banks.mappings.is_empty();
    if plaid.is_none()
        && bank_work
        && crate::plaid::connected_item_count(folder).map_or(true, |count| count > 0)
    {
        // Plaid turned off between a crash and this start: the connections
        // can't be brought in line, and the marker is how it is done later.
        return Err(
            "the company's bank connections are still to be brought in line, and Plaid is off for it; turn plaid.enabled on to finish"
                .to_owned(),
        );
    }
    if let Some(plaid) = plaid {
        let open: HashSet<String> = {
            let service = ledger.read().await;
            read_accounts(&service)
                .into_iter()
                .map(|account| account.account)
                .collect()
        };
        plaid
            .after_start_over(
                &marker.banks.mappings,
                marker.banks.forget_cursors,
                |account| open.contains(account),
            )
            .await
            .map_err(|error| format!("bringing the bank connections in line: {error}"))?;
    }
    std::fs::remove_file(folder.join(MARKER_FILE))
        .and_then(|()| synchronize_folder(folder))
        .map_err(|error| format!("ending the start-over: {error}"))
}

/// Put `restored`'s books back in `folder`, whose own have been archived:
/// its ledger files, its bank inbox, its node key. Then the archive's
/// folder goes: those books are the company's again. Run again after a
/// crash, each file is found moved or is moved.
fn put_back(folder: &Path, restored: &Path) -> Result<(), String> {
    let failed =
        |what: &str, error: std::io::Error| format!("restoring the books: {what}: {error}");
    if restored.symlink_metadata().is_err() {
        return Ok(());
    }
    for name in book_files(restored).map_err(|error| failed("listing the archive", error))? {
        let target = folder.join(&name);
        if target.symlink_metadata().is_ok() {
            return Err(format!(
                "restoring the books: {name} is both in the company's folder and in the archive being restored; one must be moved by hand"
            ));
        }
        std::fs::rename(restored.join(&name), target)
            .map_err(|error| failed(&format!("putting back {name}"), error))?;
    }
    synchronize_folder(folder).map_err(|error| failed("syncing the company's folder", error))?;
    std::fs::remove_dir_all(restored)
        .map_err(|error| failed("removing the archive put back", error))?;
    if let Some(archives) = restored.parent() {
        synchronize_folder(archives)
            .map_err(|error| failed("syncing the archives folder", error))?;
    }
    Ok(())
}

/// The bank connections archive `path` holds (`banks.json`, unit 4): none
/// for an archive made without any, or before unit 4.
pub(crate) fn archived_banks(path: &Path) -> Result<Vec<crate::plaid::BankConnection>, String> {
    let file = path.join(BANKS_FILE);
    match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| format!("the archive's {BANKS_FILE} does not read: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("the archive's {BANKS_FILE}: {error}")),
    }
}

/// The keys of a company's p2p settings that are its mesh's, not this
/// server's: they go with the books.
const MESH_KEYS: [&str; 8] = [
    "meshId",
    "swarmTopic",
    "bootstrapEndpointIds",
    "joinFrom",
    "peerAddresses",
    "peerDetails",
    "relayMode",
    "relayUrl",
];

/// The `ledger.json` of a company whose archived books are put back: the
/// current one (`current`), with the archive's (`archived`) mesh — its
/// [`MESH_KEYS`] and `auth.adminNodes`, each taken out when the archive had
/// none. Everything else is the company's as it is now: the port the
/// firewall opened, signing, Plaid.
pub(crate) fn restored_settings(current: &str, archived: &str) -> Result<String, String> {
    let read = |text: &str, whose: &str| -> Result<serde_json::Value, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
            format!(
                "the {whose} {} does not read: {error}",
                crate::config::LEDGER_FILE
            )
        })?;
        if value.is_object() {
            Ok(value)
        } else {
            Err(format!(
                "the {whose} {} is not an object",
                crate::config::LEDGER_FILE
            ))
        }
    };
    let mut value = read(current, "company's")?;
    let archived = read(archived, "archive's")?;
    let settings = value.as_object_mut().expect("an object");
    let archived_mesh = archived.get("p2p").and_then(serde_json::Value::as_object);
    let has_mesh =
        archived_mesh.is_some_and(|mesh| MESH_KEYS.iter().any(|key| mesh.contains_key(*key)));
    if has_mesh || settings.contains_key("p2p") {
        let peer_to_peer = settings
            .entry("p2p")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or("the company's p2p settings are not an object")?;
        for key in MESH_KEYS {
            match archived_mesh.and_then(|mesh| mesh.get(key)) {
                Some(archived_value) => {
                    peer_to_peer.insert(key.to_owned(), archived_value.clone());
                }
                None => {
                    peer_to_peer.remove(key);
                }
            }
        }
    }
    let archived_admins = archived
        .get("auth")
        .and_then(|authentication| authentication.get("adminNodes"))
        .cloned();
    match archived_admins {
        Some(nodes) => {
            settings
                .entry("auth")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or("the company's auth settings are not an object")?
                .insert("adminNodes".to_owned(), nodes);
        }
        None => {
            if let Some(serde_json::Value::Object(authentication)) = settings.get_mut("auth") {
                authentication.remove("adminNodes");
            }
        }
    }
    Ok(serde_json::to_string_pretty(&value).expect("JSON") + "\n")
}

/// Archive `identifier`'s folder in `folder`, if it is one: a name the
/// node makes (letters, digits, `-`), a folder in `archives/` that is not
/// a link, with an `archive.json`. Anything else is no archive.
pub(crate) fn archive_folder(folder: &Path, identifier: &str) -> Option<PathBuf> {
    let well_formed = !identifier.is_empty()
        && identifier.len() <= 80
        && identifier
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
        && !identifier.starts_with('-');
    if !well_formed {
        return None;
    }
    let path = folder.join(ARCHIVES_FOLDER).join(identifier);
    let metadata = path.symlink_metadata().ok()?;
    (metadata.is_dir() && path.join(ARCHIVE_FILE).is_file()).then_some(path)
}

/// Archive `identifier`'s description (`archive.json`).
pub(crate) fn archive_information(folder: &Path, identifier: &str) -> Option<ArchiveInformation> {
    let path = archive_folder(folder, identifier)?;
    serde_json::from_str(&std::fs::read_to_string(path.join(ARCHIVE_FILE)).ok()?).ok()
}

/// An archive's books, read into memory and never served: its `.bean`
/// and any journal, as boot reads them. None when it has no `.bean`.
fn read_archived_books(archive: &Path) -> Result<Option<LedgerService>, String> {
    let file = archive.join("ledger.bean");
    if file.symlink_metadata().is_err() {
        return Ok(None);
    }
    LedgerService::boot(&file, "archive".to_owned())
        .map(Some)
        .map_err(|error| format!("the archived books do not read: {error}"))
}

/// The archive's `auth.adminNodes`, from its `ledger.json`.
fn archived_admin_nodes(archive: &Path) -> Option<HashSet<String>> {
    admin_nodes_of(&std::fs::read_to_string(archive.join(crate::config::LEDGER_FILE)).ok()?)
}

/// The `auth.adminNodes` a `ledger.json`'s `text` names, if any, each in
/// the canonical form access records carry, as the settings read them (an
/// entry that isn't a node id is left as written: those settings don't
/// load).
pub(crate) fn admin_nodes_of(text: &str) -> Option<HashSet<String>> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let nodes = value.get("auth")?.get("adminNodes")?.as_array()?;
    Some(
        nodes
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(|raw| {
                raw.parse::<iroh::EndpointId>()
                    .map_or_else(|_| raw.to_owned(), |identifier| identifier.to_string())
            })
            .collect(),
    )
}

/// Whether archive `path`'s books read, as the company's start would read
/// them: its node key, when it has one, and its `.bean`. A restore checks
/// before anything stops, so books that can't start are never put back.
pub(crate) fn check_archived_books(path: &Path) -> Result<Option<String>, String> {
    let key = path.join(NODE_KEY_FILE);
    let node = if key.symlink_metadata().is_ok() {
        let loaded = crate::p2p_service::load_secret_key(&key)
            .map_err(|error| format!("the archive's node key does not load: {error}"))?;
        Some(loaded.author_identifier())
    } else {
        None
    };
    read_archived_books(path)?;
    Ok(node)
}

/// Give each archive in `folder` without counts — unit 1 made them — its
/// counts, worked out once from its books and saved in its `archive.json`.
/// An archive whose books don't read is left without; the next listing
/// tries again.
pub(crate) fn fill_counts(folder: &Path) {
    for (identifier, mut information) in archives(folder) {
        if information.counts.is_some() {
            continue;
        }
        let Some(path) = archive_folder(folder, &identifier) else {
            continue;
        };
        let counts = match read_archived_books(&path) {
            Ok(Some(books)) => count(&books, archived_admin_nodes(&path).as_ref()),
            Ok(None) => ArchiveCounts::default(),
            Err(error) => {
                tracing::warn!(%error, archive = %identifier, "an archive's counts could not be worked out");
                continue;
            }
        };
        information.counts = Some(counts);
        let text = serde_json::to_string_pretty(&information).expect("JSON") + "\n";
        if let Err(error) = crate::ledger_admin::write_settings(&path.join(ARCHIVE_FILE), &text) {
            tracing::warn!(%error, archive = %identifier, "an archive's counts could not be saved");
        }
    }
}

/// The bytes an archive's files take, its folders not counted.
pub(crate) fn archive_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|metadata| metadata.len())
        .sum()
}

/// Delete archive `identifier` in `folder` for good: renamed out of the
/// list first (`archives/.<id>.deleting`), then removed, so a crash part-way
/// leaves no half an archive listed; what one leaves is removed by the next
/// delete.
pub(crate) fn delete_archive(folder: &Path, identifier: &str) -> Result<(), String> {
    let archives = folder.join(ARCHIVES_FOLDER);
    let failed =
        |what: &str, error: std::io::Error| format!("deleting the archive: {what}: {error}");
    if let Ok(entries) = std::fs::read_dir(&archives) {
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && name.ends_with(".deleting") {
                std::fs::remove_dir_all(entry.path())
                    .map_err(|error| failed(&format!("removing {name}"), error))?;
            }
        }
    }
    let Some(path) = archive_folder(folder, identifier) else {
        return Err(format!("no archive \"{identifier}\""));
    };
    let deleting = archives.join(format!(".{identifier}.deleting"));
    std::fs::rename(&path, &deleting).map_err(|error| failed("taking it off the list", error))?;
    synchronize_folder(&archives).map_err(|error| failed("syncing the archives folder", error))?;
    std::fs::remove_dir_all(&deleting).map_err(|error| failed("removing its files", error))
}

/// How an archive's books are downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArchiveFile {
    /// The `.bean` as archived: every record and its signature.
    AsStored,
    /// A clean Beancount file, as the company's `/ledger.bean` gives its
    /// live books, titled `title` without a label.
    Clean,
}

/// Archive `identifier`'s books as a file: as stored, or clean.
pub(crate) fn archive_file(
    folder: &Path,
    identifier: &str,
    form: ArchiveFile,
    title: &str,
) -> Result<String, String> {
    let path =
        archive_folder(folder, identifier).ok_or_else(|| format!("no archive \"{identifier}\""))?;
    match form {
        ArchiveFile::AsStored => match std::fs::read_to_string(path.join("ledger.bean")) {
            Ok(text) => Ok(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(format!("the archived books do not read: {error}")),
        },
        ArchiveFile::Clean => {
            let Some(books) = read_archived_books(&path)? else {
                return Ok(ledger::serialize::clean_file_serialize(
                    &[],
                    &std::collections::BTreeMap::new(),
                    title,
                ));
            };
            let directives = books.current_directives();
            let metadata = crate::account_metadata::current(books.dag().account_metadata_records());
            let label = crate::company_label::current(books.dag().label_records());
            Ok(ledger::serialize::clean_file_serialize(
                &directives,
                &metadata,
                label.as_deref().unwrap_or(title),
            ))
        }
    }
}

/// Whether a start-over is under way in `folder`.
pub(crate) fn under_way(folder: &Path) -> bool {
    folder.join(MARKER_FILE).symlink_metadata().is_ok()
}

/// The company's archives in `folder`, newest first: each folder in
/// `archives/` with an `archive.json` that reads.
pub(crate) fn archives(folder: &Path) -> Vec<(String, ArchiveInformation)> {
    let Ok(entries) = std::fs::read_dir(folder.join(ARCHIVES_FOLDER)) else {
        return Vec::new();
    };
    let mut found: Vec<(String, ArchiveInformation)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let identifier = entry.file_name().to_string_lossy().into_owned();
            if identifier.starts_with('.') || !entry.path().is_dir() {
                return None;
            }
            let text = std::fs::read_to_string(entry.path().join(ARCHIVE_FILE)).ok()?;
            Some((identifier, serde_json::from_str(&text).ok()?))
        })
        .collect();
    found.sort_by(|first, second| second.0.cmp(&first.0));
    found
}

/// The books' files in `folder`: every `ledger.bean*` but the lock, the bank
/// inbox and the node key.
fn book_files(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let ledger_file = name.starts_with("ledger.bean") && name != "ledger.bean.lock";
        if ledger_file || BOOK_FILES.contains(&name.as_str()) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn read_marker(folder: &Path) -> Result<Option<Marker>, String> {
    let path = folder.join(MARKER_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("{} does not read: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn write_marker(folder: &Path, marker: &Marker) -> Result<(), String> {
    let text = serde_json::to_string_pretty(marker).expect("JSON") + "\n";
    crate::ledger_admin::write_settings(&folder.join(MARKER_FILE), &text)
        .map_err(|error| format!("writing {MARKER_FILE}: {error}"))
}

fn create_private_folder(path: &PathBuf) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        other => other,
    }
}

/// Write `folder`'s entries to disk.
fn synchronize_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::File::open(folder)?.sync_all()
}

/// Write `start-over.json` and nothing else: a start-over stopped before its
/// first move, for the tests of what the next start does with it.
#[cfg(test)]
pub(crate) fn begin_cut_short(
    folder: &Path,
    archive: &str,
    archive_information: ArchiveInformation,
    settings: String,
    kept: Kept,
) -> Result<(), String> {
    write_marker(
        folder,
        &Marker {
            version: 1,
            phase: Phase::Archiving,
            archive: archive.to_owned(),
            archive_information,
            settings,
            kept,
            restore: None,
            banks: Banks::default(),
        },
    )
}

/// Write `start-over.json` in the writing phase with `kept`: a start-over
/// whose records were committed, stopped before its marker was removed.
#[cfg(test)]
pub(crate) fn begin_writing_again(folder: &Path, kept: Kept) -> Result<(), String> {
    begin_writing_banks_again(folder, kept, Banks::default())
}

/// [`begin_writing_again`], with `banks` still to be brought in line.
#[cfg(test)]
pub(crate) fn begin_writing_banks_again(
    folder: &Path,
    kept: Kept,
    banks: Banks,
) -> Result<(), String> {
    write_marker(
        folder,
        &Marker {
            version: 1,
            phase: Phase::Writing,
            archive: "written-already".to_owned(),
            archive_information: ArchiveInformation {
                kind: "clean-slate".to_owned(),
                ..ArchiveInformation::default()
            },
            settings: String::new(),
            kept,
            restore: None,
            banks,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// 015: the new books' settings are a new mesh — a new `meshId` and
    /// topic, no peers, no `joinFrom`, `peerAddresses` or `peerDetails`, no
    /// `auth.adminNodes` — and keep the rest: the port, signing, Plaid. A
    /// custom relay with no relay URL left becomes direct; a company with
    /// neither signing nor P2P is left as it is.
    ///
    /// Bug-catch: SO-R3 (the old `meshId` kept): the old mesh's servers and
    /// the archive would verify the new books' records as their own.
    #[test]
    fn the_new_books_are_a_mesh_of_their_own_with_the_rest_kept() {
        let old = json!({
            "signing": { "enabled": true },
            "p2p": {
                "enabled": true,
                "meshId": "old-mesh",
                "swarmTopic": "openledger/old",
                "listenPort": 4440,
                "relayMode": "custom",
                "bootstrapEndpointIds": ["peer"],
                "joinFrom": "peer",
                "peerAddresses": { "peer": ["10.0.0.2:4440"] },
                "peerDetails": { "peer": { "name": "Miami" } },
            },
            "auth": { "adminNodes": ["peer"] },
            "plaid": { "enabled": true },
        });
        let new: Value =
            serde_json::from_str(&new_books_settings(&old.to_string()).expect("settings"))
                .expect("JSON");
        let peer_to_peer = &new["p2p"];
        let mesh = peer_to_peer["meshId"].as_str().expect("a meshId");
        assert_ne!(mesh, "old-mesh");
        assert_eq!(mesh.len(), 36, "a UUID: {mesh}");
        let topic = peer_to_peer["swarmTopic"].as_str().expect("a topic");
        assert!(
            topic.starts_with("openledger/") && topic != "openledger/old",
            "{topic}"
        );
        assert_eq!(peer_to_peer["bootstrapEndpointIds"], json!([]));
        for gone in ["joinFrom", "peerAddresses", "peerDetails"] {
            assert!(peer_to_peer.get(gone).is_none(), "{gone}: {new}");
        }
        assert_eq!(peer_to_peer["relayMode"], "disabled");
        assert_eq!(peer_to_peer["listenPort"], 4440);
        assert_eq!(peer_to_peer["enabled"], true);
        assert_eq!(new["signing"], json!({ "enabled": true }));
        assert_eq!(new["plaid"], json!({ "enabled": true }));
        assert_eq!(new["auth"], json!({}));

        let plain: Value =
            serde_json::from_str(&new_books_settings("{}").expect("settings")).expect("JSON");
        assert_eq!(plain, json!({}));
    }

    /// A company's folder with books, settings and a lock.
    fn company() -> tempfile::TempDir {
        let folder = tempfile::tempdir().expect("folder");
        for (name, text) in [
            ("ledger.json", r#"{ "old": true }"#),
            ("ledger.bean", "2026-01-01 open Assets:Bank\n"),
            ("ledger.bean.journal", "journal"),
            ("bank-inbox.json", "{}"),
            ("statement-inbox.json", "{}"),
            ("iroh.secret", "key"),
            ("ledger.bean.lock", ""),
        ] {
            std::fs::write(folder.path().join(name), text).expect("write");
        }
        folder
    }

    fn information() -> ArchiveInformation {
        ArchiveInformation {
            kind: "clean-slate".to_owned(),
            at: "2026-12-13T10:00:00Z".to_owned(),
            node_identifier: Some("old-node".to_owned()),
            mesh_identifier: Some("old-mesh".to_owned()),
            ..ArchiveInformation::default()
        }
    }

    /// The books archived, the lock and new settings left, the marker on to
    /// writing.
    fn assert_finished(folder: &Path) {
        let archive = folder.join("archives/20261213T100000Z-clean-slate");
        let books = [
            "ledger.bean",
            "ledger.bean.journal",
            "bank-inbox.json",
            "statement-inbox.json",
        ];
        for name in books {
            assert!(archive.join(name).is_file(), "{name} archived");
            assert!(!folder.join(name).exists(), "{name} moved");
        }
        assert_eq!(
            std::fs::read_to_string(archive.join("iroh.secret")).expect("the old key"),
            "key"
        );
        let new_key = std::fs::read_to_string(folder.join("iroh.secret")).expect("a new key");
        assert_ne!(
            new_key.trim(),
            "key",
            "the new books have a key of their own"
        );
        assert_eq!(
            std::fs::read_to_string(archive.join("ledger.json")).expect("old settings"),
            r#"{ "old": true }"#
        );
        assert!(folder.join("ledger.bean.lock").exists(), "the lock stays");
        assert_eq!(
            std::fs::read_to_string(folder.join("ledger.json")).expect("settings"),
            "{ \"new\": true }\n"
        );
        assert!(!folder
            .join("archives/.20261213T100000Z-clean-slate.partial")
            .exists());
        let marker = read_marker(folder).expect("reads").expect("a marker");
        assert_eq!(marker.phase, Phase::Writing);
        assert_eq!(
            archives(folder),
            vec![("20261213T100000Z-clean-slate".to_owned(), information())]
        );
    }

    /// 015: a start-over stopped at any step — before its first move, with
    /// some books moved, or with the archive placed but the new settings not
    /// written — is finished the same way by the next start, and running it
    /// again changes nothing.
    ///
    /// Bug-catch: SO-R5 (the marker not acted on): a company stopped mid-way
    /// boots on half its books, or on none, with its old settings; SO-R11 (a
    /// settings copy already there kept): a copy a crash cut short is the
    /// archive's settings for good, and the old mesh is lost; IM-R85 (the
    /// statements' rows left behind): the new books have the old books'
    /// bank statements waiting.
    #[test]
    fn a_start_over_stopped_at_any_step_is_finished_by_the_next_start() {
        let settings = "{ \"new\": true }\n".to_owned();
        let archive = "20261213T100000Z-clean-slate";

        let before_any_move = company();
        begin_cut_short(
            before_any_move.path(),
            archive,
            information(),
            settings.clone(),
            Kept::default(),
        )
        .expect("marker");
        finish_files(before_any_move.path()).expect("finished");
        assert_finished(before_any_move.path());
        finish_files(before_any_move.path()).expect("again");
        assert_finished(before_any_move.path());

        let some_moved = company();
        let folder = some_moved.path();
        begin_cut_short(
            folder,
            archive,
            information(),
            settings.clone(),
            Kept::default(),
        )
        .expect("marker");
        let partial = folder.join(format!("archives/.{archive}.partial"));
        std::fs::create_dir_all(&partial).expect("partial");
        std::fs::rename(folder.join("ledger.bean"), partial.join("ledger.bean")).expect("moved");
        // The settings copy cut short: what a restore reads must be whole.
        std::fs::write(partial.join("ledger.json"), "").expect("a copy cut short");
        finish_files(folder).expect("finished");
        assert_finished(folder);

        let placed = company();
        let folder = placed.path();
        begin(
            folder,
            archive,
            information(),
            settings.clone(),
            Kept::default(),
            None,
            Banks::default(),
        )
        .expect("begun");
        std::fs::write(folder.join("ledger.json"), r#"{ "old": true }"#)
            .expect("old settings back");
        let mut marker = read_marker(folder).expect("reads").expect("a marker");
        marker.phase = Phase::Archiving;
        write_marker(folder, &marker).expect("marker");
        finish_files(folder).expect("finished");
        assert_finished(folder);

        let none = tempfile::tempdir().expect("folder");
        finish_files(none.path()).expect("nothing to do");
        assert!(!none.path().join(ARCHIVES_FOLDER).exists());
    }

    /// 015 unit 2: the settings of books put back are the company's as they
    /// are now — its port, signing, Plaid — with the archive's mesh: its
    /// `meshId`, topic, peers, relay and `auth.adminNodes`, and none of the
    /// current mesh's keys the archive didn't have.
    ///
    /// Bug-catch: SO-R14 (the archive's mesh not put back): the books put
    /// back are signed under a mesh the company no longer names, and its
    /// other servers never find them.
    #[test]
    fn a_restore_puts_back_the_archives_mesh_and_keeps_the_rest() {
        let current = json!({
            "signing": { "enabled": true },
            "plaid": { "enabled": true },
            "p2p": {
                "enabled": true, "listenPort": 4440, "meshId": "new",
                "swarmTopic": "openledger/new", "bootstrapEndpointIds": [],
                "relayMode": "disabled"
            },
            "auth": {}
        })
        .to_string();
        let archived = json!({
            "signing": { "enabled": false },
            "p2p": {
                "enabled": true, "listenPort": 4999, "meshId": "old",
                "swarmTopic": "openledger/old", "bootstrapEndpointIds": ["peer"],
                "peerAddresses": { "peer": ["10.0.0.2:4440"] }, "relayMode": "custom",
                "joinFrom": "peer"
            },
            "auth": { "adminNodes": ["peer", "me"] }
        })
        .to_string();
        let restored: Value =
            serde_json::from_str(&restored_settings(&current, &archived).expect("settings"))
                .expect("JSON");
        assert_eq!(
            restored,
            json!({
                "signing": { "enabled": true },
                "plaid": { "enabled": true },
                "p2p": {
                    "enabled": true, "listenPort": 4440, "meshId": "old",
                    "swarmTopic": "openledger/old", "bootstrapEndpointIds": ["peer"],
                    "peerAddresses": { "peer": ["10.0.0.2:4440"] }, "relayMode": "custom",
                    "joinFrom": "peer"
                },
                "auth": { "adminNodes": ["peer", "me"] }
            })
        );

        let back: Value =
            serde_json::from_str(&restored_settings(&archived, "{}").expect("settings"))
                .expect("JSON");
        assert_eq!(
            back,
            json!({
                "signing": { "enabled": false },
                "p2p": { "enabled": true, "listenPort": 4999 },
                "auth": {}
            }),
            "an archive with no mesh: none"
        );
        assert!(restored_settings("{}", "[]").is_err());
    }

    /// An archive of books to put back in `folder`.
    fn archived_books(folder: &Path, identifier: &str) {
        let archive = folder.join(ARCHIVES_FOLDER).join(identifier);
        std::fs::create_dir_all(&archive).expect("the archive");
        for (name, text) in [
            ("ledger.bean", "old books\n"),
            ("bank-inbox.json", "old inbox"),
            ("iroh.secret", "old key"),
            ("ledger.json", r#"{ "archived": true }"#),
            (
                ARCHIVE_FILE,
                &serde_json::to_string(&information()).expect("JSON"),
            ),
        ] {
            std::fs::write(archive.join(name), text).expect("write");
        }
    }

    /// The archive's books put back, the company's own archived, the archive
    /// put back gone, the new settings in, the marker on to writing.
    fn assert_restored(folder: &Path, restored: &str, replaced: &str) {
        for (name, text) in [
            ("ledger.bean", "old books\n"),
            ("bank-inbox.json", "old inbox"),
            ("iroh.secret", "old key"),
        ] {
            assert_eq!(
                std::fs::read_to_string(folder.join(name)).expect("put back"),
                text,
                "{name}"
            );
        }
        assert!(!folder.join(ARCHIVES_FOLDER).join(restored).exists());
        let archive = folder.join(ARCHIVES_FOLDER).join(replaced);
        assert_eq!(
            std::fs::read_to_string(archive.join("ledger.bean")).expect("archived"),
            "2026-01-01 open Assets:Bank\n"
        );
        assert_eq!(
            std::fs::read_to_string(archive.join("iroh.secret")).expect("archived"),
            "key"
        );
        assert!(archive.join("ledger.bean.journal").is_file());
        assert_eq!(
            std::fs::read_to_string(folder.join("ledger.json")).expect("settings"),
            "{ \"restored\": true }\n"
        );
        let marker = read_marker(folder).expect("reads").expect("a marker");
        assert_eq!(marker.phase, Phase::Writing);
        assert_eq!(marker.restore.as_deref(), Some(restored));
    }

    /// 015 unit 2: a restore stopped at any step — before anything moved,
    /// or with the company's books archived and some of the archive's put
    /// back — is finished by the next start, and a second run changes
    /// nothing.
    ///
    /// Bug-catch: SO-R20 (the archive's books not put back after a crash):
    /// the company starts on no books, or half of each.
    #[test]
    fn a_restore_stopped_at_any_step_is_finished_by_the_next_start() {
        let restored = "20261201T000000Z-clean-slate";
        let replaced = "20261213T100000Z-restore";
        let settings = "{ \"restored\": true }\n".to_owned();
        let cut_short = |folder: &Path| {
            write_marker(
                folder,
                &Marker {
                    version: 1,
                    phase: Phase::Archiving,
                    archive: replaced.to_owned(),
                    archive_information: information(),
                    settings: settings.clone(),
                    kept: Kept::default(),
                    restore: Some(restored.to_owned()),
                    banks: Banks::default(),
                },
            )
            .expect("marker");
        };

        let before_any_move = company();
        archived_books(before_any_move.path(), restored);
        cut_short(before_any_move.path());
        finish_files(before_any_move.path()).expect("finished");
        assert_restored(before_any_move.path(), restored, replaced);
        finish_files(before_any_move.path()).expect("again");
        assert_restored(before_any_move.path(), restored, replaced);

        let some_put_back = company();
        let folder = some_put_back.path();
        archived_books(folder, restored);
        cut_short(folder);
        let archive = folder.join(ARCHIVES_FOLDER).join(replaced);
        std::fs::create_dir_all(&archive).expect("the archive");
        for name in [
            "ledger.bean",
            "ledger.bean.journal",
            "bank-inbox.json",
            "iroh.secret",
            "ledger.json",
        ] {
            std::fs::rename(folder.join(name), archive.join(name)).expect("archived");
        }
        std::fs::copy(archive.join("ledger.json"), folder.join("ledger.json")).expect("settings");
        std::fs::write(
            archive.join(ARCHIVE_FILE),
            serde_json::to_string(&information()).expect("JSON"),
        )
        .expect("described");
        let from = folder.join(ARCHIVES_FOLDER).join(restored);
        std::fs::rename(from.join("ledger.bean"), folder.join("ledger.bean")).expect("one back");
        finish_files(folder).expect("finished");
        assert_restored(folder, restored, replaced);
    }
}
