//! Signing in with an email and a password (`docs/build-log/013-sign-in`).
//!
//! A company's logins are kept on each server, in [`LOGINS_FILE`] in the
//! company's folder, and never in the books: nothing of them is a record,
//! journaled or sent to another server. A login belongs to one person on the
//! company's access list, by user id. It holds the person's email, the
//! Argon2id hash of their password, the SHA-256 of their setup code, and
//! their sessions, each by the SHA-256 of its token. Nothing in the file is a
//! secret in the clear.
//!
//! - **A setup code** ([`Logins::set_up`]) is how a person gets their first
//!   password, or a new one after forgetting it. An admin makes it, the node
//!   shows it once, and it lasts [`SETUP_CODE_DAYS`] unused. Making one ends
//!   the person's password and every session they have.
//! - **A session** ([`Logins::sign_in`]) is a token, [`SESSION_PREFIX`] and
//!   64 hex digits, sent as `X-Api-Key`. It carries no role: the auth check
//!   reads the person's role from the access list on every request
//!   (`crate::auth::AccessSource::session_caller`), so a revoked person's
//!   session is refused at once. Without "keep me signed in" a session ends
//!   [`IDLE_MINUTES`] after its last use or [`UNTICKED_HOURS`] after it
//!   began; with it, it has no limit. The company's cap
//!   ([`Logins::set_limit`]) bounds both, from when the session began.
//!
//! The file is node-private ([`FileTrust::NodePrivate`]) and written whole,
//! through a synced temporary file renamed over it. A folder has one
//! [`Logins`] in the process ([`Logins::shared`]), so a company restarted
//! while its old requests finish still writes through one instance. Every
//! change runs in a task of its own ([`Logins::change`]) that holds the lock
//! from the read to the write and then takes the new state: a request that
//! stops waiting (a client gone, a timeout) never leaves the file and
//! memory apart.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use ledger::journal::{open_checked, read_to_end_capped, FileTrust};

use crate::access_list::{random_bytes, sha256_hexadecimal};

/// The logins' file name inside a company's folder.
pub(crate) const LOGINS_FILE: &str = "logins.json";

/// What the file checks name it as.
const LABEL: &str = "logins";

/// The file's format.
const FORMAT_VERSION: u32 = 1;

/// The most the file may hold, written or read: some 4,000 people with
/// every session they may have.
const MAXIMUM_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// How a session's token begins: it tells a session from a key, whose 64
/// hex digits never begin so.
pub(crate) const SESSION_PREFIX: &str = "session_";

/// How long a setup code lasts unused.
pub(crate) const SETUP_CODE_DAYS: i64 = 7;

/// A session without "keep me signed in" ends this long after its last use.
pub(crate) const IDLE_MINUTES: i64 = 60;

/// And this long after it began, whatever its use.
pub(crate) const UNTICKED_HOURS: i64 = 12;

/// A session's last use is written to the file only once it has moved
/// this much, so a request writes the file at most this often per session.
/// Memory has every use; after a restart a session may end up to this much
/// early.
const LAST_USED_STEP_MINUTES: i64 = 5;

/// The most sessions one person has at once: past it, the oldest ends.
pub(crate) const MAXIMUM_SESSIONS: usize = 20;

/// A password's length, in characters.
pub(crate) const MINIMUM_PASSWORD_CHARACTERS: usize = 12;
pub(crate) const MAXIMUM_PASSWORD_CHARACTERS: usize = 256;

/// An email's length, in bytes (RFC 5321's path limit).
const MAXIMUM_EMAIL_BYTES: usize = 254;

/// The longest cap an admin may set: ten years, in hours.
pub(crate) const MAXIMUM_LIMIT_HOURS: u32 = 87_600;

/// How many passwords one server hashes at once. Each hash takes
/// [`ARGON2_MEMORY_KIBIBYTES`], and anyone may ask for one by signing in.
const HASHES_AT_ONCE: usize = 4;

/// Argon2id's settings: OWASP's floor (19 MiB, 2 passes, 1 lane).
const ARGON2_MEMORY_KIBIBYTES: u32 = 19_456;
const ARGON2_PASSES: u32 = 2;
const ARGON2_LANES: u32 = 1;

static HASHING: Semaphore = Semaphore::const_new(HASHES_AT_ONCE);

/// A hash to check a password against when the email is no one's, so an
/// unknown email takes as long as a wrong password. Made on a blocking
/// thread, the first time one is checked.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    let password = Zeroizing::new(hex::encode(random_bytes().as_slice()));
    hash_password(&password).expect("a password of 64 hex digits hashes")
});

/// The instance of each folder's logins in this process.
static OPEN: LazyLock<std::sync::Mutex<HashMap<PathBuf, Weak<Logins>>>> =
    LazyLock::new(Default::default);

#[cfg(test)]
tokio::task_local! {
    /// How many hashes a test's task asked for ([`hashing_on`]).
    pub(crate) static HASHES_ASKED: std::cell::Cell<u32>;
}

/// Why a login could not be changed or read.
#[derive(Debug)]
pub(crate) enum LoginError {
    /// The caller's input breaks a rule; the message says which.
    InvalidInput(String),
    /// The file could not be read or written.
    Io(std::io::Error),
    /// The file is not one this node wrote. The message has no value of it.
    Corrupt(String),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoginError::InvalidInput(message) => formatter.write_str(message),
            LoginError::Io(error) => write!(formatter, "the logins file: {error}"),
            LoginError::Corrupt(detail) => {
                write!(formatter, "the logins file is not valid: {detail}")
            }
        }
    }
}

impl From<std::io::Error> for LoginError {
    fn from(error: std::io::Error) -> Self {
        LoginError::Io(error)
    }
}

fn joined(error: tokio::task::JoinError) -> LoginError {
    LoginError::Io(std::io::Error::other(error))
}

/// The file, as kept. No `Debug`: it holds hashes.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoginFile {
    version: u32,
    /// The company's cap on a session's length, in hours from its start.
    session_limit_hours: Option<u32>,
    /// By user id.
    logins: BTreeMap<String, Login>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Login {
    email: String,
    /// The password's Argon2id hash, a PHC string; none until it is set.
    password: Option<String>,
    setup_code: Option<SetupCode>,
    sessions: Vec<Session>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetupCode {
    sha256: String,
    lapses: DateTime<Utc>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Session {
    sha256: String,
    began: DateTime<Utc>,
    /// The last use written to the file.
    last_used: DateTime<Utc>,
    keep_signed_in: bool,
    /// The last use seen since the file was read, kept in memory only.
    #[serde(skip)]
    seen: Option<DateTime<Utc>>,
}

impl Session {
    fn last_use(&self) -> DateTime<Utc> {
        self.seen
            .map_or(self.last_used, |seen| seen.max(self.last_used))
    }

    /// When the session ends at the latest, as of now; none, never.
    fn ends_by(&self, limit_hours: Option<u32>) -> Option<DateTime<Utc>> {
        let unticked = (!self.keep_signed_in).then(|| {
            (self.last_use() + Duration::minutes(IDLE_MINUTES))
                .min(self.began + Duration::hours(UNTICKED_HOURS))
        });
        let capped = limit_hours.map(|hours| self.began + Duration::hours(i64::from(hours)));
        match (unticked, capped) {
            (Some(first), Some(second)) => Some(first.min(second)),
            (first, second) => first.or(second),
        }
    }

    fn is_live(&self, limit_hours: Option<u32>, now: DateTime<Utc>) -> bool {
        self.ends_by(limit_hours).is_none_or(|end| now < end)
    }
}

/// What an edit of the logins did: a change is written, the rest is not.
enum Edited<T> {
    Changed(T),
    Unchanged(T),
}

/// What making a setup code hands back, this once.
pub(crate) struct SetupIssued {
    pub(crate) email: String,
    /// The code, 32 lowercase hex digits. The node keeps only its SHA-256.
    pub(crate) code: Zeroizing<String>,
    pub(crate) lapses: DateTime<Utc>,
}

/// What signing in hands back.
pub(crate) struct SessionIssued {
    pub(crate) user_identifier: String,
    /// The token, to send as `X-Api-Key`. The node keeps only its SHA-256.
    pub(crate) token: Zeroizing<String>,
    pub(crate) keep_signed_in: bool,
    pub(crate) ends_by: Option<DateTime<Utc>>,
}

/// A session the auth check accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionInUse {
    pub(crate) user_identifier: String,
    pub(crate) keep_signed_in: bool,
    pub(crate) ends_by: Option<DateTime<Utc>>,
}

/// One login, as the admin API lists it: never a hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoginSummary {
    pub(crate) user_identifier: String,
    pub(crate) email: String,
    pub(crate) password_set: bool,
    /// When the setup code waiting to be used lapses; none, there is none.
    pub(crate) setup_code_lapses: Option<DateTime<Utc>>,
    /// Sessions still live.
    pub(crate) sessions: usize,
}

/// Why setting a password was refused.
#[derive(Debug)]
pub(crate) enum SetPasswordRefusal {
    /// No live setup code is this one: the caller learns nothing more.
    Code,
    /// The code is good and the password breaks the rule; the code still
    /// works.
    Password(String),
    /// The file could not be written.
    Failed(LoginError),
}

/// One company's logins on this server.
pub(crate) struct Logins {
    folder: PathBuf,
    state: Arc<tokio::sync::Mutex<LoginFile>>,
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Logins")
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

impl Logins {
    /// The logins of `folder`, the company's folder: the instance this
    /// process has of it, or a new one read from its file.
    pub(crate) fn shared(folder: &Path) -> Result<Arc<Logins>, LoginError> {
        let key = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
        let mut open = OPEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = open.get(&key).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        let logins = Arc::new(Logins::open(folder)?);
        open.retain(|_, held| held.strong_count() > 0);
        open.insert(key, Arc::downgrade(&logins));
        Ok(logins)
    }

    /// Read `folder`'s logins into an instance of its own. No file is no
    /// logins: nothing is written until something changes. Only
    /// [`Self::shared`] and the tests open one.
    pub(crate) fn open(folder: &Path) -> Result<Logins, LoginError> {
        let path = folder.join(LOGINS_FILE);
        let options = std::fs::OpenOptions::new().read(true).clone();
        let state = match open_checked(&path, &options, FileTrust::NodePrivate, LABEL) {
            Ok(checked) => {
                let bytes =
                    read_to_end_capped(checked.file, checked.metadata.len(), MAXIMUM_FILE_BYTES)?;
                // serde's message can quote the value it met: only where.
                let state: LoginFile = serde_json::from_slice(&bytes).map_err(|error| {
                    LoginError::Corrupt(format!("line {}, column {}", error.line(), error.column()))
                })?;
                if state.version != FORMAT_VERSION {
                    return Err(LoginError::Corrupt(format!(
                        "format {} is not {FORMAT_VERSION}",
                        state.version
                    )));
                }
                state
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => LoginFile {
                version: FORMAT_VERSION,
                ..LoginFile::default()
            },
            Err(error) => return Err(LoginError::Io(error)),
        };
        Ok(Logins {
            folder: folder.to_owned(),
            state: Arc::new(tokio::sync::Mutex::new(state)),
        })
    }

    /// Run `edit` on a copy of the logins and, when it changed them, write
    /// the copy and make it the logins, all in a task of its own that runs
    /// to the end whoever waits for it.
    async fn change<T: Send + 'static>(
        &self,
        edit: impl FnOnce(&mut LoginFile) -> Result<Edited<T>, LoginError> + Send + 'static,
    ) -> Result<T, LoginError> {
        let state = Arc::clone(&self.state);
        let folder = self.folder.clone();
        let work = async move {
            let mut state = state.lock_owned().await;
            let mut changed = state.clone();
            match edit(&mut changed)? {
                Edited::Unchanged(answer) => Ok(answer),
                Edited::Changed(answer) => {
                    persist(&folder, &changed).await?;
                    *state = changed;
                    Ok(answer)
                }
            }
        };
        tokio::spawn(work).await.map_err(joined)?
    }

    /// A new setup code for `user_identifier`, with `email` for a new login
    /// (optional for one already there, which keeps its email). The
    /// person's password and every session end. `current` is everyone on the
    /// access list: a login of someone off it (revoked on another server)
    /// gives up its email to the person set up with it. Whether
    /// `user_identifier` is on the list is the caller's to check.
    pub(crate) async fn set_up(
        &self,
        user_identifier: &str,
        email: Option<&str>,
        current: BTreeSet<String>,
        now: DateTime<Utc>,
    ) -> Result<SetupIssued, LoginError> {
        let email = email.map(checked_email).transpose()?;
        let user_identifier = user_identifier.to_owned();
        let code = Zeroizing::new(hex::encode(&random_bytes()[..16]));
        let code_hash = sha256_hexadecimal(&code);
        let lapses = now + Duration::days(SETUP_CODE_DAYS);
        let email = self
            .change(move |state| {
                let email = match (email, state.logins.get(&user_identifier)) {
                    (Some(email), _) => email,
                    (None, Some(login)) => login.email.clone(),
                    (None, None) => {
                        return Err(LoginError::InvalidInput(
                            "an email is needed for a person with no login yet".to_owned(),
                        ))
                    }
                };
                let taken = state.logins.iter().any(|(other, login)| {
                    other != &user_identifier && login.email == email && current.contains(other)
                });
                if taken {
                    return Err(LoginError::InvalidInput(format!(
                        "\"{email}\" is another person's login in this company"
                    )));
                }
                state
                    .logins
                    .retain(|other, login| other == &user_identifier || login.email != email);
                state.logins.insert(
                    user_identifier,
                    Login {
                        email: email.clone(),
                        password: None,
                        setup_code: Some(SetupCode {
                            sha256: code_hash,
                            lapses,
                        }),
                        sessions: Vec::new(),
                    },
                );
                Ok(Edited::Changed(email))
            })
            .await?;
        Ok(SetupIssued {
            email,
            code,
            lapses,
        })
    }

    /// Remove `user_identifier`'s login and its sessions. `Ok(false)`: there
    /// was none.
    pub(crate) async fn remove(&self, user_identifier: &str) -> Result<bool, LoginError> {
        let user_identifier = user_identifier.to_owned();
        self.change(move |state| {
            Ok(match state.logins.remove(&user_identifier) {
                Some(_) => Edited::Changed(true),
                None => Edited::Unchanged(false),
            })
        })
        .await
    }

    /// Every login, by user id.
    pub(crate) async fn list(&self, now: DateTime<Utc>) -> Vec<LoginSummary> {
        let state = self.state.lock().await;
        state
            .logins
            .iter()
            .map(|(user_identifier, login)| LoginSummary {
                user_identifier: user_identifier.clone(),
                email: login.email.clone(),
                password_set: login.password.is_some(),
                setup_code_lapses: login
                    .setup_code
                    .as_ref()
                    .filter(|code| now < code.lapses)
                    .map(|code| code.lapses),
                sessions: login
                    .sessions
                    .iter()
                    .filter(|session| session.is_live(state.session_limit_hours, now))
                    .count(),
            })
            .collect()
    }

    /// Set a password with a setup code: the code is used up, and the
    /// person's user id is returned. The code is judged before the password,
    /// so only someone holding a good code learns the password's rule.
    pub(crate) async fn set_password(
        &self,
        code: &str,
        password: &str,
        now: DateTime<Utc>,
    ) -> Result<String, SetPasswordRefusal> {
        let code_hash = sha256_hexadecimal(code);
        let user_identifier = {
            let state = self.state.lock().await;
            match holder_of_code(&state, &code_hash, now) {
                Some(user_identifier) => user_identifier,
                None => return Err(SetPasswordRefusal::Code),
            }
        };
        check_password(password).map_err(SetPasswordRefusal::Password)?;
        let password = Zeroizing::new(password.to_owned());
        let hash = hashing(move || hash_password(&password))
            .await
            .and_then(|hashed| hashed)
            .map_err(SetPasswordRefusal::Failed)?;
        let set = self
            .change(move |state| {
                // The code may have been used or replaced while the hash was
                // made.
                if holder_of_code(state, &code_hash, now).as_deref() != Some(&user_identifier) {
                    return Ok(Edited::Unchanged(None));
                }
                let login = state
                    .logins
                    .get_mut(&user_identifier)
                    .expect("the code's holder has a login");
                login.password = Some(hash);
                login.setup_code = None;
                Ok(Edited::Changed(Some(user_identifier)))
            })
            .await
            .map_err(SetPasswordRefusal::Failed)?;
        set.ok_or(SetPasswordRefusal::Code)
    }

    /// Sign in as the person whose email is `email`, if `password` is theirs
    /// and `on_access_list` takes their user id. `None` for every refusal
    /// alike; an unknown email is checked against a dummy hash, so it takes
    /// as long as a wrong password.
    pub(crate) async fn sign_in(
        &self,
        email: &str,
        password: &str,
        keep_signed_in: bool,
        now: DateTime<Utc>,
        on_access_list: impl Fn(&str) -> bool,
    ) -> Result<Option<SessionIssued>, LoginError> {
        let email = email.trim().to_lowercase();
        let found = {
            let state = self.state.lock().await;
            state
                .logins
                .iter()
                .find(|(_, login)| login.email == email)
                .and_then(|(user_identifier, login)| {
                    login
                        .password
                        .clone()
                        .map(|hash| (user_identifier.clone(), hash))
                })
        };
        let stored = found.as_ref().map(|(_, hash)| hash.clone());
        let password = Zeroizing::new(password.to_owned());
        let matched = hashing(move || {
            let stored = stored.unwrap_or_else(|| DUMMY_HASH.clone());
            verify_password(&password, &stored)
        })
        .await?;
        let Some((user_identifier, hash)) = found.filter(|_| matched) else {
            return Ok(None);
        };
        if !on_access_list(&user_identifier) {
            return Ok(None);
        }
        let token = Zeroizing::new(format!(
            "{SESSION_PREFIX}{}",
            hex::encode(random_bytes().as_slice())
        ));
        let session = Session {
            sha256: sha256_hexadecimal(&token),
            began: now,
            last_used: now,
            keep_signed_in,
            seen: None,
        };
        let begun = self
            .change(move |state| {
                let limit_hours = state.session_limit_hours;
                let Some(login) = state
                    .logins
                    .get_mut(&user_identifier)
                    .filter(|login| login.password.as_deref() == Some(hash.as_str()))
                else {
                    // The password changed, or the login went, while it was
                    // checked.
                    return Ok(Edited::Unchanged(None));
                };
                let ends_by = session.ends_by(limit_hours);
                login
                    .sessions
                    .retain(|session| session.is_live(limit_hours, now));
                login.sessions.push(session);
                if login.sessions.len() > MAXIMUM_SESSIONS {
                    login.sessions.sort_by_key(|session| session.began);
                    let excess = login.sessions.len() - MAXIMUM_SESSIONS;
                    login.sessions.drain(..excess);
                }
                Ok(Edited::Changed(Some((user_identifier, ends_by))))
            })
            .await?;
        Ok(begun.map(|(user_identifier, ends_by)| SessionIssued {
            user_identifier,
            token,
            keep_signed_in,
            ends_by,
        }))
    }

    /// The live session whose token is `token`, its use seen now: in memory
    /// at once, in the file once it has moved [`LAST_USED_STEP_MINUTES`]. A
    /// session that has ended is dropped. Whether its person may still sign
    /// in is the caller's to check.
    pub(crate) async fn session(&self, token: &str, now: DateTime<Utc>) -> Option<SessionInUse> {
        let token_hash = sha256_hexadecimal(token);
        let (answer, to_write) = {
            let mut state = self.state.lock().await;
            let limit_hours = state.session_limit_hours;
            let (user_identifier, position) =
                state.logins.iter().find_map(|(user_identifier, login)| {
                    position_of(&login.sessions, &token_hash)
                        .map(|position| (user_identifier.clone(), position))
                })?;
            let session = &mut state.logins.get_mut(&user_identifier)?.sessions[position];
            if session.is_live(limit_hours, now) {
                session.seen = Some(now);
                let stale = now - session.last_used >= Duration::minutes(LAST_USED_STEP_MINUTES);
                let answer = SessionInUse {
                    user_identifier,
                    keep_signed_in: session.keep_signed_in,
                    ends_by: session.ends_by(limit_hours),
                };
                (Some(answer), stale)
            } else {
                (None, true)
            }
        };
        if to_write {
            let written = self
                .change(move |state| {
                    let limit_hours = state.session_limit_hours;
                    for login in state.logins.values_mut() {
                        let Some(position) = position_of(&login.sessions, &token_hash) else {
                            continue;
                        };
                        if login.sessions[position].is_live(limit_hours, now) {
                            login.sessions[position].last_used = now;
                        } else {
                            login.sessions.remove(position);
                        }
                        return Ok(Edited::Changed(()));
                    }
                    Ok(Edited::Unchanged(()))
                })
                .await;
            // An unwritten use only shortens the session after a restart;
            // memory has it.
            if let Err(error) = written {
                tracing::warn!(%error, "a session's use could not be written");
            }
        }
        answer
    }

    /// End the session whose token is `token`. `Ok(false)`: there was none.
    pub(crate) async fn sign_out(&self, token: &str) -> Result<bool, LoginError> {
        let token_hash = sha256_hexadecimal(token);
        self.change(move |state| {
            for login in state.logins.values_mut() {
                if let Some(position) = position_of(&login.sessions, &token_hash) {
                    login.sessions.remove(position);
                    return Ok(Edited::Changed(true));
                }
            }
            Ok(Edited::Unchanged(false))
        })
        .await
    }

    /// The company's cap on a session's length, in hours.
    pub(crate) async fn limit(&self) -> Option<u32> {
        self.state.lock().await.session_limit_hours
    }

    /// Set the company's cap, or take it off with none.
    pub(crate) async fn set_limit(&self, hours: Option<u32>) -> Result<(), LoginError> {
        if hours.is_some_and(|hours| hours == 0 || hours > MAXIMUM_LIMIT_HOURS) {
            return Err(LoginError::InvalidInput(format!(
                "a session's limit is 1 to {MAXIMUM_LIMIT_HOURS} hours"
            )));
        }
        self.change(move |state| {
            state.session_limit_hours = hours;
            Ok(Edited::Changed(()))
        })
        .await
    }
}

/// The user id whose live setup code hashes to `code_hash`, compared with
/// every code in constant time.
fn holder_of_code(state: &LoginFile, code_hash: &str, now: DateTime<Utc>) -> Option<String> {
    let mut holder = None;
    for (user_identifier, login) in &state.logins {
        let Some(code) = &login.setup_code else {
            continue;
        };
        if bool::from(code.sha256.as_bytes().ct_eq(code_hash.as_bytes())) && now < code.lapses {
            holder = Some(user_identifier.clone());
        }
    }
    holder
}

/// Where among `sessions` the one whose token hashes to `token_hash` is,
/// compared with every one in constant time.
fn position_of(sessions: &[Session], token_hash: &str) -> Option<usize> {
    let mut found = None;
    for (position, session) in sessions.iter().enumerate() {
        if bool::from(session.sha256.as_bytes().ct_eq(token_hash.as_bytes())) {
            found = Some(position);
        }
    }
    found
}

/// `email` as a login keeps it: trimmed and lowercased, or why it can't be.
pub(crate) fn checked_email(email: &str) -> Result<String, LoginError> {
    let email = email.trim().to_lowercase();
    let well_formed = email.len() <= MAXIMUM_EMAIL_BYTES
        && !email
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        });
    if !well_formed {
        return Err(LoginError::InvalidInput(format!(
            "an email is a name, one @ and a domain, at most {MAXIMUM_EMAIL_BYTES} bytes, with no \
             space or control character"
        )));
    }
    Ok(email)
}

/// Whether `password` keeps the rule, or the rule it breaks.
pub(crate) fn check_password(password: &str) -> Result<(), String> {
    let characters = password.chars().count();
    if !(MINIMUM_PASSWORD_CHARACTERS..=MAXIMUM_PASSWORD_CHARACTERS).contains(&characters) {
        return Err(format!(
            "a password is {MINIMUM_PASSWORD_CHARACTERS} to {MAXIMUM_PASSWORD_CHARACTERS} characters"
        ));
    }
    if password.chars().any(char::is_control) {
        return Err("a password has no control character".to_owned());
    }
    Ok(())
}

fn hasher() -> Argon2<'static> {
    let parameters = Params::new(ARGON2_MEMORY_KIBIBYTES, ARGON2_PASSES, ARGON2_LANES, None)
        .expect("Argon2's settings are in its ranges");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, parameters)
}

/// `password`'s Argon2id hash, a PHC string, with a fresh 16-byte salt.
fn hash_password(password: &str) -> Result<String, LoginError> {
    let salt = SaltString::encode_b64(&random_bytes()[..16])
        .map_err(|error| LoginError::Corrupt(error.to_string()))?;
    hasher()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| LoginError::Corrupt(error.to_string()))
}

/// Whether `password` is the one `stored`, a PHC string, was made from. A
/// stored hash of other settings than these is still checked by its own.
fn verify_password(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|parsed| {
        hasher()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

/// Check a password no one has, as a refused sign-in does where there is
/// no login to check (`crate::sign_in`): it takes as long.
pub(crate) async fn check_as_a_sign_in_does() {
    let checked = hashing(|| verify_password("", &DUMMY_HASH)).await;
    if let Err(error) = checked {
        tracing::warn!(%error, "a refused sign-in's check could not run");
    }
}

/// Run `work`, a hash, on a blocking thread, at most [`HASHES_AT_ONCE`] at
/// a time on this server.
async fn hashing<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, LoginError> {
    hashing_on(&HASHING, work).await
}

/// [`hashing`], `semaphore` counting the hashes running. The permit goes
/// with the work: a caller that stops waiting leaves the hash running, and
/// its permit with it, so no more than the permits ever run.
async fn hashing_on<T: Send + 'static>(
    semaphore: &'static Semaphore,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, LoginError> {
    #[cfg(test)]
    let _ = HASHES_ASKED.try_with(|asked| asked.set(asked.get() + 1));
    let permit = semaphore
        .acquire()
        .await
        .map_err(|error| LoginError::Io(std::io::Error::other(error)))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(joined)
}

/// Whether `bytes` may be the logins file: no more than is read back.
fn fits(bytes: &[u8]) -> Result<(), LoginError> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAXIMUM_FILE_BYTES {
        return Err(LoginError::Io(std::io::Error::other(format!(
            "the logins file would be past {MAXIMUM_FILE_BYTES} bytes: remove logins no one uses"
        ))));
    }
    Ok(())
}

/// Write `state` as `folder`'s logins file, whole, on a blocking thread.
async fn persist(folder: &Path, state: &LoginFile) -> Result<(), LoginError> {
    let bytes = Zeroizing::new(
        serde_json::to_vec_pretty(state).map_err(|error| LoginError::Corrupt(error.to_string()))?,
    );
    fits(&bytes)?;
    let folder = folder.to_owned();
    tokio::task::spawn_blocking(move || write_whole(&folder, &bytes))
        .await
        .map_err(joined)??;
    Ok(())
}

/// Write `bytes` as `folder`'s logins file, whole: to a fresh node-private
/// file beside it, synced, renamed over it, and the folder synced.
fn write_whole(folder: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let path = folder.join(LOGINS_FILE);
    let random = random_bytes();
    let temporary = folder.join(format!(".{LOGINS_FILE}.{}.tmp", hex::encode(&random[..8])));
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
            std::fs::rename(&temporary, &path)
        },
    );
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Ok(directory) = std::fs::File::open(folder) {
        let _ = directory.sync_all();
    }
    Ok(())
}

#[cfg(test)]
#[path = "logins_tests.rs"]
mod tests;
