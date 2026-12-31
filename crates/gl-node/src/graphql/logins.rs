//! The admin API for logins (`docs/build-log/013-sign-in`): `setUpLogin`,
//! `removeLogin` and `logins`.
//!
//! All three are in [`crate::access_control::ADMIN_FIELDS`], so only an
//! admin reaches a resolver here, and in [`super::me::PEOPLE_FIELDS`], so a
//! server with no access list refuses them (`NO_ACCESS_LIST`). They are not
//! access records: a login is kept on the server it was set up on
//! (`crate::logins`), so a server outside `auth.adminNodes` sets up its own.

use async_graphql::{Context, Result, SimpleObject};
use chrono::{DateTime, SecondsFormat, Utc};

use super::access::{access_source, refusal};
use crate::logins::LoginError;

/// What `setUpLogin` returns: the login and, this once, its setup code.
#[derive(SimpleObject)]
pub struct LoginSetup {
    #[graphql(name = "userId")]
    pub user_identifier: String,
    pub email: String,
    /// The setup code, 32 hex digits, for the person to set their password
    /// with (`POST /set-password`). Shown this once: the server keeps only
    /// its SHA-256, so a lost code is replaced by a new `setUpLogin`.
    pub setup_code: String,
    /// When the code lapses unused, in UTC: 7 days from now.
    pub setup_code_lapses: String,
}

/// One login on this server, as `logins` lists it: never a hash.
#[derive(SimpleObject)]
#[graphql(name = "Login")]
pub struct PersonLogin {
    #[graphql(name = "userId")]
    pub user_identifier: String,
    pub email: String,
    /// Whether the person has set a password.
    pub password_set: bool,
    /// When the setup code waiting to be used lapses, in UTC; none when no
    /// code is waiting.
    pub setup_code_lapses: Option<String>,
    /// How many sessions of the person are live.
    pub sessions: i32,
}

/// A time as these fields give it: UTC, to the second.
fn shown(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub(super) fn login_error(error: LoginError) -> async_graphql::Error {
    match error {
        LoginError::InvalidInput(message) => refusal("INVALID_INPUT", message),
        error => {
            tracing::error!(%error, "the logins could not be used");
            refusal(
                "INTERNAL",
                "the server could not read or write its logins; its log says why".to_owned(),
            )
        }
    }
}

/// A new setup code for a person on the access list.
pub(super) async fn set_up_login(
    context: &Context<'_>,
    user_identifier: String,
    email: Option<String>,
) -> Result<LoginSetup> {
    let source = access_source(context)?;
    let list = source.current().await;
    if !list.users.contains_key(&user_identifier) {
        return Err(refusal(
            "INVALID_INPUT",
            format!("no one with user id {user_identifier:?} is on the access list"),
        ));
    }
    let current = list.users.keys().cloned().collect();
    let logins = source.logins().await.map_err(login_error)?;
    let issued = logins
        .set_up(&user_identifier, email.as_deref(), current, Utc::now())
        .await
        .map_err(login_error)?;
    Ok(LoginSetup {
        user_identifier,
        email: issued.email,
        setup_code: issued.code.to_string(),
        setup_code_lapses: shown(issued.lapses),
    })
}

/// Remove a person's login on this server, and its sessions.
pub(super) async fn remove_login(context: &Context<'_>, user_identifier: String) -> Result<bool> {
    let logins = access_source(context)?
        .logins()
        .await
        .map_err(login_error)?;
    logins.remove(&user_identifier).await.map_err(login_error)
}

/// Every login on this server.
pub(super) async fn logins(context: &Context<'_>) -> Result<Vec<PersonLogin>> {
    let logins = access_source(context)?
        .logins()
        .await
        .map_err(login_error)?;
    Ok(logins
        .list(Utc::now())
        .await
        .into_iter()
        .map(|login| PersonLogin {
            user_identifier: login.user_identifier,
            email: login.email,
            password_set: login.password_set,
            setup_code_lapses: login.setup_code_lapses.map(shown),
            sessions: i32::try_from(login.sessions).unwrap_or(i32::MAX),
        })
        .collect())
}

/// The company's cap on a session's length on this server, in hours.
pub(super) async fn session_limit(context: &Context<'_>) -> Result<Option<i32>> {
    let logins = access_source(context)?
        .logins()
        .await
        .map_err(login_error)?;
    Ok(logins
        .limit()
        .await
        .map(|hours| i32::try_from(hours).unwrap_or(i32::MAX)))
}

/// Set the company's cap, or take it off with none; answers the cap kept.
pub(super) async fn set_session_limit(
    context: &Context<'_>,
    hours: Option<i32>,
) -> Result<Option<i32>> {
    let logins = access_source(context)?
        .logins()
        .await
        .map_err(login_error)?;
    let hours = hours
        .map(|hours| {
            u32::try_from(hours).map_err(|_| {
                refusal(
                    "INVALID_INPUT",
                    format!(
                        "a session's limit is 1 to {} hours",
                        crate::logins::MAXIMUM_LIMIT_HOURS
                    ),
                )
            })
        })
        .transpose()?;
    logins.set_limit(hours).await.map_err(login_error)?;
    session_limit(context).await
}

/// After a revoke on this server: the person's login here goes too. On the
/// company's other servers the access list refuses their sessions.
pub(super) async fn remove_after_revoke(context: &Context<'_>, user_identifier: &str) {
    let Some(source) = context.data_opt::<crate::auth::AccessSource>() else {
        return;
    };
    let removed = match source.logins().await {
        Ok(logins) => logins.remove(user_identifier).await,
        Err(error) => Err(error),
    };
    if let Err(error) = removed {
        tracing::warn!(%error, "a revoked person's login could not be removed; its sessions are refused anyway");
    }
}
