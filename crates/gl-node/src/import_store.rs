//! Imports waiting to be approved (`docs/build-log/017-imports`, unit 2).
//!
//! A file sent to be imported is kept beside the books, in `imports/` in the
//! ledger's folder, on the server it was sent to: it is not in the books, and
//! other servers don't have it. While it is being sent, its parts are files
//! of their own. Once finished and found good it is two files: what it is and
//! where each entry stands (`<identifier>.json`), and its entries as the node writes
//! them (`<identifier>.entries`), each found by its offset, so a page of a large
//! import reads only its own entries.
//!
//! An identifier is 32 lowercase hex digits the node made up, checked before it is
//! part of any path. Every file is node-private, as the bank inbox is
//! ([`FileTrust::NodePrivate`]): written through a fresh file beside it,
//! synced, renamed over it, and the folder synced; read only if it is a
//! regular file this uid owns that nobody else can read or write.
//!
//! What changes an import (staging it, an approval, a drop) holds
//! [`ImportStore::changing`] from before it reads the import until it has
//! written it back, so two calls at once never write over each other.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use ledger::journal::{open_checked, read_to_end_capped, FileTrust};
use serde::{Deserialize, Serialize};

/// The most entries one import holds.
pub(crate) const MAXIMUM_ENTRIES: usize = 50_000;

/// The most bytes one import's parts come to.
pub(crate) const MAXIMUM_BYTES: u64 = 32 * 1024 * 1024;

/// The most parts one import is sent in.
pub(crate) const MAXIMUM_PARTS: u32 = 1_000;

/// The most imports of one ledger being sent at a time.
pub(crate) const MAXIMUM_BEGUN: usize = 10;

/// The most imports one ledger's review list holds.
pub(crate) const MAXIMUM_STAGED: usize = 50;

/// The most bytes of what the store keeps of one import beside its entries.
const MAXIMUM_STAGED_BYTES: u64 = 64 * 1024 * 1024;

/// How long an import begun and not finished is kept, and a file a crash
/// left.
const BEGUN_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// What the files are called in a refusal to open one.
const LABEL: &str = "import";

/// One lock a ledger's imports folder: see [`ImportStore::changing`].
static CHANGING: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

/// Why the store couldn't do what was asked.
#[derive(Debug)]
pub(crate) enum ImportError {
    /// No such import: never begun, finished already, or dropped.
    NoSuchImport,
    /// What was sent breaks a limit; the words say which.
    Refused(String),
    Io(std::io::Error),
}

impl From<std::io::Error> for ImportError {
    fn from(error: std::io::Error) -> Self {
        ImportError::Io(error)
    }
}

/// An import being sent: what `beginImport` was told.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Begun {
    pub name: String,
    pub source: String,
    #[serde(default)]
    pub by: Option<String>,
    pub at: String,
}

/// An account an import opens.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedOpen {
    pub account: String,
    pub date: chrono::NaiveDate,
    #[serde(default)]
    pub currencies: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

/// One entry of an import, and where it stands.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedEntry {
    /// The line it starts on in the file sent, from 1; none for an entry
    /// that didn't come as text.
    #[serde(default)]
    pub line: Option<usize>,
    pub date: chrono::NaiveDate,
    /// Where its text is in the entries file.
    pub offset: u64,
    pub length: u32,
    /// The entry the books had for it, when it was staged or approved.
    #[serde(default)]
    pub have: Option<String>,
    /// The entry an approval wrote for it.
    #[serde(default)]
    pub written: Option<String>,
    /// Dropped from the list by a person.
    #[serde(default)]
    pub discarded: bool,
}

/// An import, as staged.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedFile {
    #[serde(rename = "id")]
    pub identifier: String,
    pub name: String,
    pub source: String,
    #[serde(default)]
    pub by: Option<String>,
    pub at: String,
    /// The SHA-256 of what was sent, in hex: the same file again is found
    /// by it.
    pub digest: String,
    #[serde(default)]
    pub left_out: BTreeMap<String, usize>,
    #[serde(default)]
    pub opens: Vec<StagedOpen>,
    /// The batches its approvals made, the latest first.
    #[serde(default)]
    pub batches: Vec<String>,
    pub entries: Vec<StagedEntry>,
}

/// The imports of one ledger.
#[derive(Debug, Clone)]
pub(crate) struct ImportStore {
    directory: PathBuf,
}

/// Whether `identifier` is an import's identifier as the node makes one.
fn is_identifier(identifier: &str) -> bool {
    identifier.len() == 32
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether the file with `metadata` was last written over [`BEGUN_KEPT`] ago.
fn is_stale(metadata: std::io::Result<std::fs::Metadata>) -> bool {
    let modified = metadata.and_then(|metadata| metadata.modified());
    modified.is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age > BEGUN_KEPT))
}

impl ImportStore {
    /// The store of the ledger whose file is `ledger_file`.
    pub(crate) fn beside(ledger_file: &Path) -> Self {
        let folder = ledger_file.parent().unwrap_or_else(|| Path::new("."));
        ImportStore {
            directory: folder.join("imports"),
        }
    }

    /// Become the one call changing this ledger's imports, until the guard
    /// is dropped. Taken with no ledger lock and no write permit held, and
    /// before the import is read.
    pub(crate) async fn changing(&self) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(locks.entry(self.directory.clone()).or_default())
        };
        lock.lock_owned().await
    }

    fn path(&self, identifier: &str, extension: &str) -> Result<PathBuf, ImportError> {
        if !is_identifier(identifier) {
            return Err(ImportError::NoSuchImport);
        }
        Ok(self.directory.join(format!("{identifier}.{extension}")))
    }

    /// Make the imports folder, for this user only.
    fn make_folder(&self) -> std::io::Result<()> {
        if self.directory.is_dir() {
            return Ok(());
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.directory)
    }

    /// Write `bytes` to `path` whole: to a fresh node-private file beside
    /// it, synced, then renamed over it, and the folder synced.
    fn write_whole(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let name = path.file_name().and_then(|name| name.to_str());
        let random = crate::access_list::random_bytes();
        let temporary = self.directory.join(format!(
            ".{}.{}.tmp",
            name.unwrap_or_default(),
            hex::encode(&random[..8])
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let written = open_checked(&temporary, &options, FileTrust::NodePrivate, LABEL).and_then(
            |mut checked| {
                checked.file.write_all(bytes)?;
                checked.file.sync_all()?;
                std::fs::rename(&temporary, path)
            },
        );
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        if let Ok(directory) = std::fs::File::open(&self.directory) {
            let _ = directory.sync_all();
        }
        Ok(())
    }

    /// The file at `path`, node-private, of at most `maximum` bytes.
    fn read_whole(path: &Path, maximum: u64) -> std::io::Result<Vec<u8>> {
        let options = std::fs::OpenOptions::new().read(true).clone();
        let checked = open_checked(path, &options, FileTrust::NodePrivate, LABEL)?;
        read_to_end_capped(checked.file, checked.metadata.len(), maximum)
    }

    /// The names of the folder's files that end with `ending`.
    fn named(&self, ending: &str) -> Vec<String> {
        let files = std::fs::read_dir(&self.directory).into_iter().flatten();
        let names = files.flatten().filter_map(|file| {
            let name = file.file_name().to_str()?.to_owned();
            name.ends_with(ending).then_some(name)
        });
        names.collect()
    }

    /// Begin an import: its identifier. First, imports begun over a day ago
    /// and never finished are dropped, with what a crash left behind.
    pub(crate) fn begin(&self, identifier: &str, begun: &Begun) -> Result<(), ImportError> {
        let path = self.path(identifier, "begun")?;
        self.make_folder()?;
        self.sweep();
        if self.named(".begun").len() >= MAXIMUM_BEGUN {
            return Err(ImportError::Refused(format!(
                "at most {MAXIMUM_BEGUN} imports are being sent at a time: finish one or drop it"
            )));
        }
        let bytes = serde_json::to_vec(begun).map_err(std::io::Error::other)?;
        Ok(self.write_whole(&path, &bytes)?)
    }

    /// Drop what is over a day old and will never be used: an import begun
    /// and not finished, a file a crashed write left, and entries whose
    /// import was never kept.
    fn sweep(&self) {
        for name in self.named(".begun") {
            let stale = is_stale(std::fs::metadata(self.directory.join(&name)));
            if let (true, Some(identifier)) = (stale, name.strip_suffix(".begun")) {
                self.drop_begun(identifier);
            }
        }
        let left = self.named(".tmp").into_iter();
        let left = left.filter(|name| name.starts_with('.'));
        let orphans = self.named(".entries").into_iter().filter(|name| {
            let identifier = name.strip_suffix(".entries").unwrap_or_default();
            let kept = self.path(identifier, "json");
            kept.is_ok_and(|kept| !kept.exists())
        });
        for name in left.chain(orphans) {
            let path = self.directory.join(name);
            let whose = std::fs::symlink_metadata(&path);
            if whose
                .as_ref()
                .is_ok_and(|whose| whose.file_type().is_file())
                && is_stale(whose)
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// The parts sent of `identifier`, by number.
    fn parts(&self, identifier: &str) -> Vec<(u32, PathBuf)> {
        let prefix = format!("{identifier}.part.");
        let files = std::fs::read_dir(&self.directory).into_iter().flatten();
        let mut parts: Vec<(u32, PathBuf)> = files
            .flatten()
            .filter_map(|file| {
                let name = file.file_name();
                let number = name.to_str()?.strip_prefix(&prefix)?.parse().ok()?;
                Some((number, file.path()))
            })
            .collect();
        parts.sort_unstable_by_key(|(number, _)| *number);
        parts
    }

    /// Keep part `part` of the import `identifier`, in place of one sent under that
    /// number before.
    pub(crate) fn add_part(
        &self,
        identifier: &str,
        part: u32,
        bytes: &[u8],
    ) -> Result<(), ImportError> {
        if !self.path(identifier, "begun")?.exists() {
            return Err(ImportError::NoSuchImport);
        }
        if part >= MAXIMUM_PARTS {
            return Err(ImportError::Refused(format!(
                "a part's number is below {MAXIMUM_PARTS}"
            )));
        }
        let others = self.parts(identifier).into_iter();
        let others = others.filter(|(number, _)| *number != part);
        let held: u64 = others
            .filter_map(|(_, path)| Some(std::fs::metadata(path).ok()?.len()))
            .sum();
        if held + bytes.len() as u64 > MAXIMUM_BYTES {
            return Err(ImportError::Refused(format!(
                "an import is at most {MAXIMUM_BYTES} bytes"
            )));
        }
        let path = self.path(identifier, &format!("part.{part}"))?;
        Ok(self.write_whole(&path, bytes)?)
    }

    /// What was said when `identifier` was begun.
    pub(crate) fn begun(&self, identifier: &str) -> Result<Begun, ImportError> {
        let begun = Self::read_whole(&self.path(identifier, "begun")?, MAXIMUM_BYTES);
        let begun = begun.map_err(|_| ImportError::NoSuchImport)?;
        Ok(serde_json::from_slice(&begun).map_err(std::io::Error::other)?)
    }

    /// What was said when `identifier` was begun, and its parts joined in the order
    /// of their numbers.
    pub(crate) fn joined(&self, identifier: &str) -> Result<(Begun, Vec<u8>), ImportError> {
        let begun = self.begun(identifier)?;
        let mut joined = Vec::new();
        for (_, path) in self.parts(identifier) {
            joined.extend(Self::read_whole(&path, MAXIMUM_BYTES)?);
        }
        Ok((begun, joined))
    }

    /// Forget an import being sent, with its parts.
    pub(crate) fn drop_begun(&self, identifier: &str) {
        for (_, path) in self.parts(identifier) {
            let _ = std::fs::remove_file(path);
        }
        if let Ok(path) = self.path(identifier, "begun") {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Whether the review list has room for one more import; or why not.
    pub(crate) fn has_room(&self) -> Result<(), ImportError> {
        if self.named(".json").len() >= MAXIMUM_STAGED {
            return Err(ImportError::Refused(format!(
                "the review list holds at most {MAXIMUM_STAGED} imports: approve or drop one"
            )));
        }
        Ok(())
    }

    /// Keep `staged` and its entries' text, which its entries' offsets are
    /// into.
    pub(crate) fn stage(&self, staged: &StagedFile, entries: &str) -> Result<(), ImportError> {
        self.make_folder()?;
        self.has_room()?;
        let path = self.path(&staged.identifier, "entries")?;
        self.write_whole(&path, entries.as_bytes())?;
        self.save(staged)
    }

    /// Keep where `staged`'s entries stand now.
    pub(crate) fn save(&self, staged: &StagedFile) -> Result<(), ImportError> {
        let bytes = serde_json::to_vec(staged).map_err(std::io::Error::other)?;
        let path = self.path(&staged.identifier, "json")?;
        Ok(self.write_whole(&path, &bytes)?)
    }

    /// The import `identifier`.
    pub(crate) fn load(&self, identifier: &str) -> Result<StagedFile, ImportError> {
        let path = self.path(identifier, "json")?;
        let bytes = match Self::read_whole(&path, MAXIMUM_STAGED_BYTES) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ImportError::NoSuchImport)
            }
            Err(error) => return Err(ImportError::Io(error)),
        };
        Ok(serde_json::from_slice(&bytes).map_err(std::io::Error::other)?)
    }

    /// Every import staged, the latest first. One that can't be read is
    /// left out, and said in the log.
    pub(crate) fn list(&self) -> Vec<StagedFile> {
        let names = self.named(".json").into_iter();
        let mut staged: Vec<StagedFile> = names
            .filter_map(|name| {
                let identifier = name.strip_suffix(".json")?;
                match self.load(identifier) {
                    Ok(staged) => Some(staged),
                    Err(ImportError::NoSuchImport) => None,
                    Err(error) => {
                        tracing::error!(identifier, ?error, "an import can't be read");
                        None
                    }
                }
            })
            .collect();
        staged.sort_by(|first, second| {
            (&second.at, &second.identifier).cmp(&(&first.at, &first.identifier))
        });
        staged
    }

    /// The text of each of `entries`, in their order: one read of the file.
    pub(crate) fn texts(
        &self,
        identifier: &str,
        entries: &[&StagedEntry],
    ) -> Result<Vec<String>, ImportError> {
        let path = self.path(identifier, "entries")?;
        let options = std::fs::OpenOptions::new().read(true).clone();
        let mut file = open_checked(&path, &options, FileTrust::NodePrivate, LABEL)?.file;
        let mut texts = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut bytes = vec![0; entry.length as usize];
            file.seek(SeekFrom::Start(entry.offset))?;
            file.read_exact(&mut bytes)?;
            texts.push(String::from_utf8(bytes).map_err(std::io::Error::other)?);
        }
        Ok(texts)
    }

    /// Drop the import `identifier`: from the list, or one still being sent.
    pub(crate) fn remove(&self, identifier: &str) -> Result<(), ImportError> {
        let staged = self.path(identifier, "json")?;
        if staged.exists() {
            std::fs::remove_file(staged)?;
            let _ = std::fs::remove_file(self.path(identifier, "entries")?);
            return Ok(());
        }
        if !self.path(identifier, "begun")?.exists() {
            return Err(ImportError::NoSuchImport);
        }
        self.drop_begun(identifier);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begun() -> Begun {
        Begun {
            name: "books.bean".to_owned(),
            source: "bean".to_owned(),
            by: None,
            at: "2026-12-16T10:00:00Z".to_owned(),
        }
    }

    const IDENTIFIER: &str = "0123456789abcdef0123456789abcdef";

    /// An import's parts are joined in the order of their numbers, exactly
    /// as sent, a part sent again replacing the one before. An identifier that isn't
    /// the node's is no import, wherever it points; nor is one never begun.
    /// Too much is refused. Staged, an entry's text is read by its offset.
    ///
    /// Bug-catch: IM-R4 (parts joined out of the order of their numbers),
    /// IM-R6 (an identifier used as a path), IM-R7 (no limit on an import's
    /// size), IM-R37 (no limit on an import's parts).
    #[test]
    fn an_import_is_kept_in_parts_and_then_by_its_entries() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = ImportStore::beside(&folder.path().join("ledger.bean"));
        let never = store.add_part(IDENTIFIER, 0, b"x");
        assert!(matches!(never, Err(ImportError::NoSuchImport)), "{never:?}");
        store.begin(IDENTIFIER, &begun()).expect("begun");
        store.add_part(IDENTIFIER, 2, b"lo wor").expect("kept");
        store.add_part(IDENTIFIER, 10, b"ld").expect("kept");
        store.add_part(IDENTIFIER, 1, b"HEL").expect("kept");
        store.add_part(IDENTIFIER, 1, b"hel").expect("kept again");
        let (said, joined) = store.joined(IDENTIFIER).expect("joined");
        assert_eq!(
            (said.name.as_str(), joined.as_slice()),
            ("books.bean", &b"hello world"[..])
        );

        for identifier in ["../x", "", "0123456789ABCDEF0123456789ABCDEF"] {
            let refused = store.begin(identifier, &begun());
            assert!(
                matches!(refused, Err(ImportError::NoSuchImport)),
                "{identifier}"
            );
        }
        assert!(!folder.path().join("x.begun").exists());
        let too_many = store.add_part(IDENTIFIER, MAXIMUM_PARTS, b"x");
        assert!(
            matches!(too_many, Err(ImportError::Refused(_))),
            "{too_many:?}"
        );
        let big = vec![b'x'; usize::try_from(MAXIMUM_BYTES).expect("fits")];
        let too_much = store.add_part(IDENTIFIER, 3, &big);
        assert!(
            matches!(too_much, Err(ImportError::Refused(_))),
            "{too_much:?}"
        );

        let entry = |offset: u64, length: u32| StagedEntry {
            line: Some(1),
            date: chrono::NaiveDate::from_ymd_opt(2026, 1, 2).expect("a date"),
            offset,
            length,
            have: None,
            written: None,
            discarded: false,
        };
        let staged = StagedFile {
            identifier: IDENTIFIER.to_owned(),
            name: said.name,
            source: said.source,
            by: None,
            at: said.at,
            digest: "d".to_owned(),
            left_out: BTreeMap::new(),
            opens: Vec::new(),
            batches: Vec::new(),
            entries: vec![entry(0, 5), entry(6, 5)],
        };
        store.stage(&staged, "hello world").expect("staged");
        store.drop_begun(IDENTIFIER);
        assert!(matches!(
            store.joined(IDENTIFIER),
            Err(ImportError::NoSuchImport)
        ));
        assert_eq!(store.load(IDENTIFIER).expect("loaded"), staged);
        assert_eq!(store.list(), std::slice::from_ref(&staged));
        let second = [&staged.entries[1], &staged.entries[0]];
        assert_eq!(
            store.texts(IDENTIFIER, &second).expect("read"),
            ["world", "hello"]
        );
        store.remove(IDENTIFIER).expect("removed");
        assert!(store.list().is_empty());
        assert!(matches!(
            store.remove(IDENTIFIER),
            Err(ImportError::NoSuchImport)
        ));
    }

    fn numbered(number: usize) -> String {
        format!("{number:032x}")
    }

    fn staged(identifier: &str) -> StagedFile {
        StagedFile {
            identifier: identifier.to_owned(),
            name: "books.bean".to_owned(),
            source: "bean".to_owned(),
            by: None,
            at: "2026-12-16T10:00:00Z".to_owned(),
            digest: "d".to_owned(),
            left_out: BTreeMap::new(),
            opens: Vec::new(),
            batches: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// An import's files are this user's alone, in a folder of this user's
    /// alone, and one that others could write is not read. A ledger holds so
    /// many imports being sent and so many in its list, and no more; one
    /// being sent is dropped like one in the list.
    ///
    /// Bug-catch: IM-R27 (an import's file readable by others), IM-R28 (a
    /// file anyone could have written read as an import), IM-R29 (no limit
    /// on imports being sent), IM-R30 (no limit on the list), IM-R31 (an
    /// import being sent can't be dropped).
    #[cfg(unix)]
    #[test]
    fn an_imports_files_are_private_and_counted() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().expect("a folder");
        let store = ImportStore::beside(&folder.path().join("ledger.bean"));
        let mode = |path: &Path| {
            let metadata = std::fs::metadata(path).expect("there");
            metadata.permissions().mode() & 0o777
        };
        for number in 0..MAXIMUM_BEGUN {
            store.begin(&numbered(number), &begun()).expect("begun");
        }
        let first = numbered(0);
        let part = store.path(&first, "part.0").expect("a path");
        store.add_part(&first, 0, b"x").expect("kept");
        assert_eq!(mode(&part), 0o600);
        assert_eq!(mode(&store.directory), 0o700);
        let one_more = store.begin(&numbered(99), &begun());
        assert!(
            matches!(one_more, Err(ImportError::Refused(_))),
            "{one_more:?}"
        );
        // Dropped while being sent, it makes room for another.
        store.remove(&first).expect("dropped");
        assert!(!part.exists());
        assert!(matches!(
            store.add_part(&first, 0, b"x"),
            Err(ImportError::NoSuchImport)
        ));
        store.begin(&numbered(99), &begun()).expect("room again");

        for number in 0..MAXIMUM_STAGED {
            store.stage(&staged(&numbered(number)), "").expect("staged");
        }
        let full = store.stage(&staged(&numbered(98)), "");
        assert!(matches!(full, Err(ImportError::Refused(_))), "{full:?}");
        assert!(matches!(store.has_room(), Err(ImportError::Refused(_))));
        assert_eq!(store.list().len(), MAXIMUM_STAGED);
        // One that others could write is no import to read.
        let kept = store.path(&first, "json").expect("a path");
        let open_to_all = std::fs::Permissions::from_mode(0o666);
        std::fs::set_permissions(&kept, open_to_all).expect("set");
        assert!(matches!(store.load(&first), Err(ImportError::Io(_))));
        assert_eq!(store.list().len(), MAXIMUM_STAGED - 1);
    }

    /// What will never be used is dropped when an import is next begun: one
    /// begun over a day ago with its parts, a file a crashed write left, and
    /// entries whose import was never kept. What is younger stays.
    ///
    /// Bug-catch: IM-R32 (an import begun and left is kept for ever), IM-R38
    /// (what a crash left is kept for ever).
    #[test]
    fn what_is_left_behind_is_dropped_after_a_day() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = ImportStore::beside(&folder.path().join("ledger.bean"));
        let (old, young) = (numbered(1), numbered(2));
        for identifier in [&old, &young] {
            store.begin(identifier, &begun()).expect("begun");
            store.add_part(identifier, 0, b"x").expect("kept");
        }
        let left = |name: &str| {
            let path = store.directory.join(name);
            std::fs::write(&path, b"x").expect("written");
            path
        };
        let files = [
            left(&format!(".{old}.json.0011223344556677.tmp")),
            left(&format!("{}.entries", numbered(3))),
            store.path(&old, "begun").expect("a path"),
        ];
        let young_files = [
            left(&format!(".{young}.json.0011223344556677.tmp")),
            left(&format!("{}.entries", numbered(4))),
        ];
        let long_ago = std::time::SystemTime::now() - 2 * BEGUN_KEPT;
        for path in &files {
            let file = std::fs::File::options().write(true).open(path);
            file.and_then(|file| file.set_modified(long_ago))
                .expect("aged");
        }
        store.begin(&numbered(5), &begun()).expect("begun");
        for path in &files {
            assert!(!path.exists(), "{}", path.display());
        }
        assert!(!store.path(&old, "part.0").expect("a path").exists());
        for path in &young_files {
            assert!(path.exists(), "{}", path.display());
        }
        assert_eq!(store.joined(&young).expect("still there").1, b"x");
    }

    /// One call at a time changes a ledger's imports: a second waits for the
    /// first to be done. Another ledger's are not held up.
    ///
    /// Bug-catch: IM-R33 (each call with a lock of its own).
    #[tokio::test]
    async fn one_call_at_a_time_changes_a_ledgers_imports() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = ImportStore::beside(&folder.path().join("acme/ledger.bean"));
        let other = ImportStore::beside(&folder.path().join("other/ledger.bean"));
        let held = store.changing().await;
        let again = ImportStore::beside(&folder.path().join("acme/ledger.bean"));
        let short = std::time::Duration::from_millis(50);
        let waited = tokio::time::timeout(short, again.changing()).await;
        assert!(waited.is_err(), "a second call got in");
        let elsewhere = tokio::time::timeout(short, other.changing()).await;
        assert!(elsewhere.is_ok(), "another ledger's imports were held up");
        drop(held);
        let now = tokio::time::timeout(short, again.changing()).await;
        assert!(now.is_ok(), "the lock was never given back");
    }
}
