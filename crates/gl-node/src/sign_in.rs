//! The three calls a person makes without a key
//! (`docs/build-log/013-sign-in`): `POST /sign-in`, `POST /set-password` and
//! `POST /sign-out`, and their `/ledgers/<name>/` forms.
//!
//! They are not GraphQL: every GraphQL request needs a key the company
//! accepts (deny by default, `crate::access_control`), and these are made by
//! someone who has none yet. Each is served by the company's own router
//! (`crate::ledgers::ledger_router`), outside its key check, and charged to
//! the strangers' per-address budget (`crate::ledgers::Ledgers::dispatch_keyless`).
//!
//! A company this node does not serve answers each call exactly as a
//! refusal there does, so no call tells which companies a node serves. For
//! the same reason a body that can't be read is refused as a wrong password
//! or a wrong code is. Only someone holding a good setup code learns the
//! password's rule (`INVALID_INPUT`).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tracing::error;
use zeroize::Zeroizing;

use crate::auth::AccessSource;
use crate::ledgers::refusal;
use crate::logins::SetPasswordRefusal;

/// What the three calls need: the company's access list and logins; none
/// on a server that keeps no access list (signing or auth off), where every
/// call is refused.
#[derive(Clone)]
struct SignInState {
    access: Option<AccessSource>,
}

/// The company router's keyless routes.
pub(crate) fn routes(access: Option<AccessSource>) -> Router {
    Router::new()
        .route("/sign-in", post(sign_in))
        .route("/set-password", post(set_password))
        .route("/sign-out", post(sign_out))
        .with_state(SignInState { access })
}

/// Every refusal of a sign-in: a wrong password, an unknown email, a login
/// with no password yet, a person off the access list, a company not served.
pub(crate) fn sign_in_refused() -> Response {
    refusal(
        StatusCode::UNAUTHORIZED,
        "SIGN_IN_REFUSED",
        "the email or the password is not right".to_owned(),
    )
}

/// Every refusal of a setup code: used, replaced, lapsed, never made, or a
/// company not served.
pub(crate) fn setup_code_refused() -> Response {
    refusal(
        StatusCode::UNAUTHORIZED,
        "SETUP_CODE_REFUSED",
        "this setup code is not waiting here: it was used or replaced, or it lapsed; ask an \
         admin for a new one"
            .to_owned(),
    )
}

/// What signing out answers, whatever was sent: a session that wasn't one
/// is signed out too.
pub(crate) fn signed_out() -> Response {
    Json(json!({ "signedOut": true })).into_response()
}

/// The three calls, for `crate::ledgers::Ledgers::dispatch_keyless`.
#[derive(Clone, Copy)]
pub(crate) enum Keyless {
    SignIn,
    SetPassword,
    SignOut,
}

impl Keyless {
    /// The path the company's router serves it at.
    pub(crate) fn path(self) -> &'static str {
        match self {
            Keyless::SignIn => "/sign-in",
            Keyless::SetPassword => "/set-password",
            Keyless::SignOut => "/sign-out",
        }
    }

    /// What it answers where there are no logins to look at: a company not
    /// served, or one with no access list. A refused sign-in still checks a
    /// password, so it takes as long as one refused by a company that has
    /// logins. A setup code and a sign-out are judged with no hash anywhere.
    pub(crate) async fn refused(self) -> Response {
        match self {
            Keyless::SignIn => {
                crate::logins::check_as_a_sign_in_does().await;
                sign_in_refused()
            }
            Keyless::SetPassword => setup_code_refused(),
            Keyless::SignOut => signed_out(),
        }
    }
}

/// The logins can't be read: the cause goes to the log, and the call is
/// answered as `call` is with no logins, so a broken file tells a stranger
/// nothing.
async fn unreadable(error: &crate::logins::LoginError, call: Keyless) -> Response {
    error!(%error, "the logins could not be read");
    call.refused().await
}

fn failed(error: &crate::logins::LoginError) -> Response {
    error!(%error, "the logins could not be used");
    refusal(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL",
        "the server could not read or write its logins; its log says why".to_owned(),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignInBody {
    email: String,
    password: String,
    #[serde(default)]
    keep_signed_in: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetPasswordBody {
    code: String,
    password: String,
}

/// `POST /sign-in` with `{email, password, keepSignedIn}`: a session, or
/// [`sign_in_refused`].
async fn sign_in(State(state): State<SignInState>, body: Bytes) -> Response {
    let Some(access) = state.access else {
        return Keyless::SignIn.refused().await;
    };
    let Ok(body) = serde_json::from_slice::<SignInBody>(&body) else {
        return Keyless::SignIn.refused().await;
    };
    let password = Zeroizing::new(body.password);
    let logins = match access.logins().await {
        Ok(logins) => logins,
        Err(error) => return unreadable(&error, Keyless::SignIn).await,
    };
    let list = access.current().await;
    let now = chrono::Utc::now();
    let today = now.date_naive();
    let issued = logins
        .sign_in(&body.email, &password, body.keep_signed_in, now, |user| {
            list.caller_of(user, today).is_some()
        })
        .await;
    match issued {
        Ok(Some(issued)) => Json(json!({
            "session": issued.token.as_str(),
            "userId": issued.user_identifier,
            "keepSignedIn": issued.keep_signed_in,
            "endsBy": issued.ends_by.map(|end| end.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        }))
        .into_response(),
        Ok(None) => sign_in_refused(),
        Err(error) => failed(&error),
    }
}

/// `POST /set-password` with `{code, password}`: the person's user id, or
/// [`setup_code_refused`], or `INVALID_INPUT` for a password outside the
/// rule with a good code.
async fn set_password(State(state): State<SignInState>, body: Bytes) -> Response {
    let Some(access) = state.access else {
        return setup_code_refused();
    };
    let Ok(body) = serde_json::from_slice::<SetPasswordBody>(&body) else {
        return setup_code_refused();
    };
    let code = Zeroizing::new(body.code);
    let password = Zeroizing::new(body.password);
    let logins = match access.logins().await {
        Ok(logins) => logins,
        Err(error) => return unreadable(&error, Keyless::SetPassword).await,
    };
    match logins
        .set_password(&code, &password, chrono::Utc::now())
        .await
    {
        Ok(user_identifier) => Json(json!({ "userId": user_identifier })).into_response(),
        Err(SetPasswordRefusal::Code) => setup_code_refused(),
        Err(SetPasswordRefusal::Password(message)) => {
            refusal(StatusCode::BAD_REQUEST, "INVALID_INPUT", message)
        }
        Err(SetPasswordRefusal::Failed(error)) => failed(&error),
    }
}

/// `POST /sign-out` with the session as `X-Api-Key`: it ends, and the
/// answer is [`signed_out`] whatever was sent.
async fn sign_out(State(state): State<SignInState>, headers: HeaderMap) -> Response {
    let token = headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        .filter(|token| token.starts_with(crate::logins::SESSION_PREFIX));
    let (Some(access), Some(token)) = (state.access, token) else {
        return signed_out();
    };
    let logins = match access.logins().await {
        Ok(logins) => logins,
        // No session can be checked either while the file can't be read.
        Err(error) => return unreadable(&error, Keyless::SignOut).await,
    };
    match logins.sign_out(token).await {
        Ok(_) => signed_out(),
        Err(error) => failed(&error),
    }
}

#[cfg(test)]
#[path = "sign_in_tests.rs"]
mod tests;
