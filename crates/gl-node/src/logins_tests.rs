//! `Logins`' rules (`docs/build-log/013-sign-in`, unit 1).

use std::future::Future;

use chrono::{DateTime, Duration, TimeZone, Utc};

use super::*;

const ADA: &str = "u_00000000000000a1";
const BEN: &str = "u_00000000000000b2";
const PASSWORD: &str = "correct horse battery";

fn start() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 4, 9, 0, 0).unwrap()
}

fn anyone(_: &str) -> bool {
    true
}

/// Everyone on the access list: Ada and Ben.
fn people() -> std::collections::BTreeSet<String> {
    [ADA, BEN].map(str::to_owned).into()
}

/// A folder with Ada's login, her password set.
async fn with_password() -> (tempfile::TempDir, Logins) {
    let folder = tempfile::tempdir().unwrap();
    let logins = Logins::open(folder.path()).unwrap();
    let issued = logins
        .set_up(ADA, Some("Ada@Example.com "), people(), start())
        .await
        .unwrap();
    assert_eq!(issued.email, "ada@example.com");
    logins
        .set_password(&issued.code, PASSWORD, start())
        .await
        .unwrap();
    (folder, logins)
}

async fn signed_in(logins: &Logins, keep_signed_in: bool, now: DateTime<Utc>) -> SessionIssued {
    logins
        .sign_in("ada@example.com", PASSWORD, keep_signed_in, now, anyone)
        .await
        .unwrap()
        .expect("signed in")
}

/// A setup code sets a password once: used, it is refused, as is a code
/// never made.
///
/// Bug-catch: setting a password leaves the setup code in place, so it
/// sets another password later.
#[tokio::test]
async fn a_setup_code_sets_a_password_once() {
    let folder = tempfile::tempdir().unwrap();
    let logins = Logins::open(folder.path()).unwrap();
    let issued = logins
        .set_up(ADA, Some("ada@example.com"), people(), start())
        .await
        .unwrap();
    assert_eq!(issued.code.len(), 32);
    assert_eq!(
        logins
            .set_password(&issued.code, PASSWORD, start())
            .await
            .unwrap(),
        ADA
    );
    assert!(matches!(
        logins
            .set_password(&issued.code, "another good password", start())
            .await,
        Err(SetPasswordRefusal::Code)
    ));
    assert!(matches!(
        logins
            .set_password(&"0".repeat(32), PASSWORD, start())
            .await,
        Err(SetPasswordRefusal::Code)
    ));
    let listed = logins.list(start()).await;
    assert_eq!(listed.len(), 1);
    assert!(listed[0].password_set);
    assert_eq!(listed[0].setup_code_lapses, None);
}

/// A setup code lasts seven days unused, and not a second more.
///
/// Bug-catch: a setup code with no end, or one judged by when it was
/// made.
#[tokio::test]
async fn a_setup_code_lapses_after_seven_days() {
    let folder = tempfile::tempdir().unwrap();
    let logins = Logins::open(folder.path()).unwrap();
    let issued = logins
        .set_up(ADA, Some("ada@example.com"), people(), start())
        .await
        .unwrap();
    assert_eq!(issued.lapses, start() + Duration::days(7));
    assert!(matches!(
        logins
            .set_password(&issued.code, PASSWORD, issued.lapses)
            .await,
        Err(SetPasswordRefusal::Code)
    ));
    let just_before = issued.lapses - Duration::seconds(1);
    logins
        .set_password(&issued.code, PASSWORD, just_before)
        .await
        .unwrap();
}

/// A password outside the rule is refused once the code is found good,
/// and the code still works after.
///
/// Bug-catch: the rule judged before the code (a stranger learns it from
/// any code), or a refused password using up the code.
#[tokio::test]
async fn a_password_outside_the_rule_is_refused_and_the_code_kept() {
    let folder = tempfile::tempdir().unwrap();
    let logins = Logins::open(folder.path()).unwrap();
    let issued = logins
        .set_up(ADA, Some("ada@example.com"), people(), start())
        .await
        .unwrap();
    for bad in ["short", &"x".repeat(257), "twelve chars\nwith a line"] {
        assert!(
            matches!(
                logins.set_password(&issued.code, bad, start()).await,
                Err(SetPasswordRefusal::Password(_))
            ),
            "{bad:?}"
        );
    }
    assert!(matches!(
        logins.set_password(&"0".repeat(32), "short", start()).await,
        Err(SetPasswordRefusal::Code)
    ));
    logins
        .set_password(&issued.code, "exactly 12 c", start())
        .await
        .unwrap();
}

/// Signing in takes the person's email in any case and their password,
/// and only while the access list has them.
///
/// Bug-catch: a wrong password let in, an email compared as typed, or a
/// person off the access list signed in.
#[tokio::test]
async fn signing_in_needs_the_password_and_the_access_list() {
    let (_folder, logins) = with_password().await;
    let sign_in = |email: &'static str, password: &'static str, listed: bool| {
        let logins = &logins;
        async move {
            logins
                .sign_in(email, password, false, start(), |_| listed)
                .await
                .unwrap()
        }
    };
    assert!(sign_in("ada@example.com", "wrong password!", true)
        .await
        .is_none());
    assert!(sign_in("nobody@example.com", PASSWORD, true)
        .await
        .is_none());
    assert!(sign_in("ada@example.com", PASSWORD, false).await.is_none());
    let issued = sign_in(" ADA@example.COM", PASSWORD, true)
        .await
        .expect("signed in");
    assert_eq!(issued.user_identifier, ADA);
    assert!(issued.token.starts_with(SESSION_PREFIX));
    assert_eq!(issued.token.len(), SESSION_PREFIX.len() + 64);
    let session = logins.session(&issued.token, start()).await.unwrap();
    assert_eq!(session.user_identifier, ADA);
}

/// A new setup code ends the person's password and every session.
///
/// Bug-catch: a new code leaving the old password or the sessions working.
#[tokio::test]
async fn a_new_setup_code_ends_the_password_and_the_sessions() {
    let (_folder, logins) = with_password().await;
    let issued = signed_in(&logins, true, start()).await;
    let again = logins.set_up(ADA, None, people(), start()).await.unwrap();
    assert_eq!(again.email, "ada@example.com");
    assert!(logins.session(&issued.token, start()).await.is_none());
    assert!(logins
        .sign_in("ada@example.com", PASSWORD, false, start(), anyone)
        .await
        .unwrap()
        .is_none());
    let listed = logins.list(start()).await;
    assert!(!listed[0].password_set);
    assert_eq!(listed[0].sessions, 0);
}

/// Without "keep me signed in" a session ends an hour after its last use,
/// or 12 hours after it began, used or not.
///
/// Bug-catch: no idle limit, or no total limit, on an unticked session.
#[tokio::test]
async fn an_unticked_session_ends_idle_or_after_twelve_hours() {
    let (_folder, logins) = with_password().await;
    let idle = signed_in(&logins, false, start()).await;
    assert_eq!(idle.ends_by, Some(start() + Duration::hours(1)));
    assert!(logins
        .session(&idle.token, start() + Duration::minutes(59))
        .await
        .is_some());
    // Used at 59 minutes, it lasts to an hour after that.
    assert!(logins
        .session(&idle.token, start() + Duration::minutes(118))
        .await
        .is_some());
    assert!(logins
        .session(&idle.token, start() + Duration::minutes(178))
        .await
        .is_none());
    // Gone for good once ended, even at a time it would have been live.
    assert!(logins
        .session(&idle.token, start() + Duration::minutes(118))
        .await
        .is_none());

    let busy = signed_in(&logins, false, start()).await;
    let mut now = start();
    while now < start() + Duration::hours(12) - Duration::minutes(30) {
        now += Duration::minutes(30);
        assert!(logins.session(&busy.token, now).await.is_some(), "{now}");
    }
    assert!(logins
        .session(&busy.token, start() + Duration::hours(12))
        .await
        .is_none());
}

/// With "keep me signed in" a session has no limit but the company's cap,
/// counted from when it began.
///
/// Bug-catch: a ticked session given the unticked limits, or the cap not
/// applied to it.
#[tokio::test]
async fn a_ticked_session_lasts_until_the_cap() {
    let (_folder, logins) = with_password().await;
    let kept = signed_in(&logins, true, start()).await;
    assert_eq!(kept.ends_by, None);
    let much_later = start() + Duration::days(1000);
    let session = logins.session(&kept.token, much_later).await.unwrap();
    assert_eq!(session.ends_by, None);
    assert!(session.keep_signed_in);

    logins.set_limit(Some(24)).await.unwrap();
    assert_eq!(logins.limit().await, Some(24));
    let capped = signed_in(&logins, true, start()).await;
    assert_eq!(capped.ends_by, Some(start() + Duration::hours(24)));
    assert!(logins
        .session(&capped.token, start() + Duration::hours(23))
        .await
        .is_some());
    assert!(logins
        .session(&capped.token, start() + Duration::hours(24))
        .await
        .is_none());
    // The cap applies to the sessions begun before it, too.
    assert!(logins.session(&kept.token, much_later).await.is_none());

    // And it shortens an unticked session's 12 hours.
    logins.set_limit(Some(2)).await.unwrap();
    let short = signed_in(&logins, false, start()).await;
    assert_eq!(short.ends_by, Some(start() + Duration::hours(1)));
    // Used at 55 and 110 minutes, it would idle to 170: the cap ends it at
    // 120.
    for minutes in [55, 110] {
        let session = logins
            .session(&short.token, start() + Duration::minutes(minutes))
            .await
            .unwrap();
        assert!(session.ends_by <= Some(start() + Duration::hours(2)));
    }
    assert!(logins
        .session(&short.token, start() + Duration::hours(2))
        .await
        .is_none());

    logins.set_limit(None).await.unwrap();
    assert_eq!(logins.limit().await, None);
    for refused in [0, MAXIMUM_LIMIT_HOURS + 1] {
        assert!(matches!(
            logins.set_limit(Some(refused)).await,
            Err(LoginError::InvalidInput(_))
        ));
    }
}

/// Logins and sessions are read back whole after a restart, from a file
/// only this user may read, with no code, token or password in it.
///
/// Bug-catch: a change kept only in memory, or the file written for
/// anyone to read.
#[tokio::test]
async fn logins_are_kept_privately_across_a_restart() {
    let (folder, logins) = with_password().await;
    let issued = signed_in(&logins, false, start()).await;
    // A use past the step is written, so the session lasts from it.
    let used = start() + Duration::minutes(50);
    assert!(logins.session(&issued.token, used).await.is_some());
    let waiting = logins
        .set_up(BEN, Some("ben@example.com"), people(), start())
        .await
        .unwrap();
    logins.set_limit(Some(48)).await.unwrap();
    drop(logins);

    let path = folder.path().join(LOGINS_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    for secret in [issued.token.as_str(), waiting.code.as_str(), PASSWORD] {
        assert!(!text.contains(secret));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let reopened = Logins::open(folder.path()).unwrap();
    assert_eq!(reopened.limit().await, Some(48));
    assert!(reopened
        .session(&issued.token, used + Duration::minutes(59))
        .await
        .is_some());
    reopened
        .set_password(&waiting.code, "ben's own password", start())
        .await
        .unwrap();
    assert!(reopened
        .sign_in("ada@example.com", PASSWORD, false, start(), anyone)
        .await
        .unwrap()
        .is_some());
}

/// A file this node did not write is refused, not taken as no logins.
///
/// Bug-catch: a broken file read as empty, which a write then replaces.
#[test]
fn a_broken_file_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(LOGINS_FILE);
    std::fs::write(&path, "{\"version\": 1, \"logins\": ").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(matches!(
        Logins::open(folder.path()),
        Err(LoginError::Corrupt(_))
    ));
}

/// A person has at most 20 sessions: the 21st ends the oldest.
///
/// Bug-catch: sessions without a bound, which signing in again and again
/// grows.
#[tokio::test]
async fn a_person_has_at_most_twenty_sessions() {
    let (_folder, logins) = with_password().await;
    let first = signed_in(&logins, true, start()).await;
    let mut last = None;
    for minute in 1..=MAXIMUM_SESSIONS {
        let now = start() + Duration::minutes(i64::try_from(minute).unwrap());
        last = Some(signed_in(&logins, true, now).await);
    }
    assert!(logins.session(&first.token, start()).await.is_none());
    assert!(logins
        .session(&last.unwrap().token, start())
        .await
        .is_some());
    assert_eq!(logins.list(start()).await[0].sessions, MAXIMUM_SESSIONS);
}

/// Signing out ends that session and no other.
///
/// Bug-catch: sign-out ending nothing, or every session of the person.
#[tokio::test]
async fn signing_out_ends_one_session() {
    let (_folder, logins) = with_password().await;
    let laptop = signed_in(&logins, true, start()).await;
    let phone = signed_in(&logins, true, start()).await;
    assert!(logins.sign_out(&laptop.token).await.unwrap());
    assert!(!logins.sign_out(&laptop.token).await.unwrap());
    assert!(logins.session(&laptop.token, start()).await.is_none());
    assert!(logins.session(&phone.token, start()).await.is_some());
}

/// An email is one person's login in a company, and must look like one.
///
/// Bug-catch: two people signing in with one email, the first found
/// winning.
#[tokio::test]
async fn an_email_is_one_persons() {
    let (_folder, logins) = with_password().await;
    assert!(matches!(
        logins
            .set_up(BEN, Some("ADA@example.com"), people(), start())
            .await,
        Err(LoginError::InvalidInput(_))
    ));
    assert!(matches!(
        logins.set_up(BEN, None, people(), start()).await,
        Err(LoginError::InvalidInput(_))
    ));
    for bad in [
        "",
        "ben",
        "@example.com",
        "ben@",
        "ben@a@b",
        "ben smith@example.com",
    ] {
        assert!(checked_email(bad).is_err(), "{bad:?}");
    }
    // Ada's own email again is a new code for her.
    logins
        .set_up(ADA, Some("ada@example.com"), people(), start())
        .await
        .unwrap();
    assert!(logins.remove(ADA).await.unwrap());
    assert!(!logins.remove(ADA).await.unwrap());
    logins
        .set_up(BEN, Some("ada@example.com"), people(), start())
        .await
        .unwrap();
}

/// A change whose caller stops waiting (a client gone, a timeout) still
/// lands in memory as in the file.
///
/// Bug-catch: the change run in the caller's task, so a sign-out dropped
/// while it writes ends the session in the file and leaves it live in
/// memory.
#[tokio::test]
async fn a_change_its_caller_stops_waiting_for_still_lands() {
    let (_folder, logins) = with_password().await;
    let issued = signed_in(&logins, true, start()).await;
    {
        let mut signing_out = std::pin::pin!(logins.sign_out(&issued.token));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(signing_out.as_mut().poll(&mut context).is_pending());
    }
    for _ in 0..200 {
        if logins.session(&issued.token, start()).await.is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the session signed out is still live in memory");
}

/// No more hashes run than the permits, even when callers stop waiting.
///
/// Bug-catch: the permit held by the caller, so one that stops waiting
/// frees it while its hash runs, and another starts.
#[tokio::test]
async fn the_hash_limit_holds_when_callers_stop_waiting() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static PERMITS: Semaphore = Semaphore::const_new(HASHES_AT_ONCE);
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    static MOST: AtomicUsize = AtomicUsize::new(0);
    fn work() {
        let running = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
        MOST.fetch_max(running, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(300));
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
    let abandoned: Vec<_> = (0..HASHES_AT_ONCE)
        .map(|_| tokio::spawn(hashing_on(&PERMITS, work)))
        .collect();
    while RUNNING.load(Ordering::SeqCst) < HASHES_AT_ONCE {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    for task in &abandoned {
        task.abort();
    }
    let waited: Vec<_> = (0..HASHES_AT_ONCE)
        .map(|_| tokio::spawn(hashing_on(&PERMITS, work)))
        .collect();
    for task in waited {
        task.await.unwrap().unwrap();
    }
    assert_eq!(MOST.load(Ordering::SeqCst), HASHES_AT_ONCE);
}

/// An email no one has is checked against a hash, as a wrong password is,
/// so it takes as long.
///
/// Bug-catch: an unknown email answered at once, which tells it from a
/// person's by the time.
#[tokio::test]
async fn an_unknown_email_is_checked_against_a_hash() {
    let (_folder, logins) = with_password().await;
    for email in ["nobody@example.com", "ada@example.com"] {
        let asked = HASHES_ASKED
            .scope(std::cell::Cell::new(0), async {
                let refused = logins
                    .sign_in(email, "wrong password!", false, start(), anyone)
                    .await
                    .unwrap();
                assert!(refused.is_none());
                HASHES_ASKED.with(std::cell::Cell::get)
            })
            .await;
        assert_eq!(asked, 1, "{email}");
    }
}

/// An unticked session idles from its last request, one not yet written
/// to the file included.
///
/// Bug-catch: a use seen only when it is written, so a session in use ends
/// up to five minutes after its last request.
#[tokio::test]
async fn an_unticked_session_idles_from_its_last_request() {
    let (_folder, logins) = with_password().await;
    let issued = signed_in(&logins, false, start()).await;
    // Three minutes in: too soon to be written.
    assert!(logins
        .session(&issued.token, start() + Duration::minutes(3))
        .await
        .is_some());
    assert!(logins
        .session(&issued.token, start() + Duration::minutes(62))
        .await
        .is_some());
}

/// The login of someone off the access list (revoked on another server)
/// gives up its email to the person set up with it, who can then sign in.
///
/// Bug-catch: the email kept by a login no one can use, or left on both
/// logins, so signing in finds the old one.
#[tokio::test]
async fn a_login_left_behind_gives_up_its_email() {
    let (_folder, logins) = with_password().await;
    let only_ben = [BEN.to_owned()].into();
    let issued = logins
        .set_up(BEN, Some("ada@example.com"), only_ben, start())
        .await
        .unwrap();
    logins
        .set_password(&issued.code, "ben's own password", start())
        .await
        .unwrap();
    let listed = logins.list(start()).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].user_identifier, BEN);
    let signed = logins
        .sign_in(
            "ada@example.com",
            "ben's own password",
            false,
            start(),
            anyone,
        )
        .await
        .unwrap()
        .expect("Ben signs in");
    assert_eq!(signed.user_identifier, BEN);
}

/// A folder has one instance of its logins in the process, so a change
/// through one is what the other sees.
///
/// Bug-catch: each caller reading the folder into its own instance, the
/// last to write undoing the others.
#[tokio::test]
async fn a_folder_has_one_instance_of_its_logins() {
    let folder = tempfile::tempdir().unwrap();
    let first = Logins::shared(folder.path()).unwrap();
    let second = Logins::shared(folder.path()).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    first.set_limit(Some(5)).await.unwrap();
    assert_eq!(second.limit().await, Some(5));
}

/// A file of another format is refused, not read as this one.
///
/// Bug-catch: the format not checked, so a later format's file is taken
/// for this one and written back without what it added.
#[test]
fn a_file_of_another_format_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(LOGINS_FILE);
    std::fs::write(
        &path,
        r#"{"version": 2, "sessionLimitHours": null, "logins": {}}"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(matches!(
        Logins::open(folder.path()),
        Err(LoginError::Corrupt(_))
    ));
}

/// A file larger than is read back is never written.
///
/// Bug-catch: a file written that the next start refuses, every sign-in
/// then failing.
#[test]
fn a_file_past_the_limit_is_not_written() {
    let limit = usize::try_from(MAXIMUM_FILE_BYTES).unwrap();
    assert!(fits(&vec![b' '; limit]).is_ok());
    assert!(fits(&vec![b' '; limit + 1]).is_err());
}
