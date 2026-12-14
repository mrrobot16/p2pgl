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
/// The bank inbox and the node key: the books' besides the ledger files.
const NODE_KEY_FILE: &str = "iroh.secret";
const BOOK_FILES: [&str; 2] = [crate::bank_inbox::BANK_INBOX_FILE, NODE_KEY_FILE];

/// What the company keeps, read from the books before they move.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Kept {
    pub people: Vec<KeptPerson>,
    pub label: Option<String>,
    pub fiscal_year_start: Option<String>,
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
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArchiveInformation {
    /// How the books were archived: `clean-slate`.
    pub kind: String,
    /// When, in UTC (RFC 3339).
    pub at: String,
    /// This server's node id in those books' mesh, if it had one.
    #[serde(rename = "nodeId")]
    pub node_identifier: Option<String>,
    /// Those books' mesh.
    #[serde(rename = "meshId")]
    pub mesh_identifier: Option<String>,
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
    }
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

/// Begin starting `folder`'s books over: write `start-over.json`, then
/// [`finish_files`]. The company must be stopped.
pub(crate) fn begin(
    folder: &Path,
    archive: &str,
    archive_information: ArchiveInformation,
    settings: String,
    kept: Kept,
) -> Result<(), String> {
    let marker = Marker {
        version: 1,
        phase: Phase::Archiving,
        archive: archive.to_owned(),
        archive_information,
        settings,
        kept,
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
    crate::ledger_admin::write_settings(&folder.join(crate::config::LEDGER_FILE), &marker.settings)
        .map_err(|error| failed("writing the new settings", error))?;
    // The new books are a new identity: a company that had a node key gets a
    // new one now, as `addLedger` makes one, so a company that signs without
    // replicating can start (a missing key is an operator error there). A run
    // after a crash loads the key this one made.
    if archive.join(NODE_KEY_FILE).symlink_metadata().is_ok() {
        crate::p2p_service::load_or_create_secret_key(&folder.join(NODE_KEY_FILE)).map_err(
            |error| format!("starting the books over: making the new node key: {error}"),
        )?;
    }
    marker.phase = Phase::Writing;
    write_marker(folder, &marker)
}

/// Write what the company keeps into the books started over at
/// `ledger_path`, as this server, in one commit, and end the start-over (the
/// marker removed). Nothing to do without one. Called as the company starts,
/// before anything is served: a person written again keeps their user id
/// and key hash, so their key works on the new books.
pub(crate) async fn write_kept(
    ledger_path: &Path,
    ledger: &SharedLedger,
    signer: &Arc<dyn SignatureProvider>,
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
    let written = read_kept(&service, None);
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
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(|error| format!("writing what the company keeps: {error}"))?;
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(|error| format!("writing what the company keeps: {error}"))?;
    std::fs::remove_file(folder.join(MARKER_FILE))
        .and_then(|()| synchronize_folder(folder))
        .map_err(|error| format!("ending the start-over: {error}"))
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

/// Copy `from` to a new file `to`, readable by this user only, synced.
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
        },
    )
}

/// Write `start-over.json` in the writing phase with `kept`: a start-over
/// whose records were committed, stopped before its marker was removed.
#[cfg(test)]
pub(crate) fn begin_writing_again(folder: &Path, kept: Kept) -> Result<(), String> {
    write_marker(
        folder,
        &Marker {
            version: 1,
            phase: Phase::Writing,
            archive: "written-already".to_owned(),
            archive_information: ArchiveInformation {
                kind: "clean-slate".to_owned(),
                at: String::new(),
                node_identifier: None,
                mesh_identifier: None,
            },
            settings: String::new(),
            kept,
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
        }
    }

    /// The books archived, the lock and new settings left, the marker on to
    /// writing.
    fn assert_finished(folder: &Path) {
        let archive = folder.join("archives/20261213T100000Z-clean-slate");
        for name in ["ledger.bean", "ledger.bean.journal", "bank-inbox.json"] {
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
    /// archive's settings for good, and the old mesh is lost.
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
}
