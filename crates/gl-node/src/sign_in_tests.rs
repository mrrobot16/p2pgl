//! Signing in through the node's router (`docs/build-log/013-sign-in`,
//! unit 1): the keyless calls, a session as `X-Api-Key`, and the admin API.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

const PASSWORD: &str = "a long enough password";

/// `POST path` with `body`, and `key` as `X-Api-Key` when given.
async fn post(node: &TestNode, path: &str, key: Option<&str>, body: &str) -> (StatusCode, Value) {
    let mut request = Request::post(path)
        .header("host", "127.0.0.1")
        .header("content-type", "application/json");
    if let Some(key) = key {
        request = request.header("x-api-key", key);
    }
    let response = node
        .application
        .clone()
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn graphql(node: &TestNode, key: &str, query: &str) -> (StatusCode, Value) {
    node.post(key, json!({ "query": query })).await
}

fn code(body: &Value) -> Option<&str> {
    body["errors"][0]["extensions"]["code"].as_str()
}

/// A person granted `role` by the operator: their user id.
async fn person(node: &TestNode, name: &str, role: &str) -> String {
    let (_, body) = graphql(
        node,
        OPERATOR,
        &format!("mutation {{ grantAccess(name: \"{name}\", role: {role}) {{ userId }} }}"),
    )
    .await;
    body["data"]["grantAccess"]["userId"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned()
}

/// A setup code for `user` with `email`, made by `key`.
async fn setup_code(node: &TestNode, key: &str, user: &str, email: &str) -> String {
    let (_, body) = graphql(
        node,
        key,
        &format!(
            "mutation {{ setUpLogin(userId: \"{user}\", email: \"{email}\") \
             {{ userId email setupCode setupCodeLapses }} }}"
        ),
    )
    .await;
    let setup = &body["data"]["setUpLogin"];
    assert_eq!(setup["userId"], user, "{body}");
    setup["setupCode"].as_str().unwrap().to_owned()
}

/// A person with a password, signed in: their session.
async fn signed_in(node: &TestNode, role: &str, email: &str, keep: bool) -> (String, String) {
    let user = person(node, "Ana Ruiz", role).await;
    let code = setup_code(node, OPERATOR, &user, email).await;
    let (status, body) = post(
        node,
        "/set-password",
        None,
        &json!({ "code": code, "password": PASSWORD }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["userId"], user.as_str());
    let (status, body) = post(
        node,
        "/sign-in",
        None,
        &json!({ "email": email, "password": PASSWORD, "keepSignedIn": keep }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["userId"], user.as_str());
    assert_eq!(body["keepSignedIn"], keep);
    (user, body["session"].as_str().unwrap().to_owned())
}

/// A person set up by an admin sets a password, signs in, works with the
/// session as their key, and signs out.
///
/// Bug-catch: the auth check not looking sessions up (every session
/// refused), or sign-out leaving the session working.
#[tokio::test]
async fn a_person_sets_a_password_signs_in_and_signs_out() {
    let node = node(true, None);
    let (user, session) = signed_in(&node, "WRITE", "ana@example.com", false).await;
    let (status, body) = graphql(&node, &session, "{ me { userId role } }").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["me"]["userId"], user.as_str());
    assert_eq!(body["data"]["me"]["role"], "WRITE");
    let (_, body) = graphql(
        &node,
        &session,
        r#"mutation { openAccount(name: "Assets:Bank", date: "2026-01-02") }"#,
    )
    .await;
    assert!(body["errors"].is_null(), "{body}");

    let (_, body) = graphql(
        &node,
        OPERATOR,
        "{ logins { userId email passwordSet setupCodeLapses sessions } }",
    )
    .await;
    assert_eq!(
        body["data"]["logins"],
        json!([{ "userId": user, "email": "ana@example.com", "passwordSet": true,
                 "setupCodeLapses": null, "sessions": 1 }])
    );

    let (status, body) = post(&node, "/sign-out", Some(&session), "{}").await;
    assert_eq!(
        (status, &body),
        (StatusCode::OK, &json!({ "signedOut": true }))
    );
    let (status, _) = graphql(&node, &session, "{ me { userId } }").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Signing out again, or with nothing, still answers the same.
    let (status, body) = post(&node, "/sign-out", Some(&session), "{}").await;
    assert_eq!(
        (status, &body),
        (StatusCode::OK, &json!({ "signedOut": true }))
    );
    let (status, _) = post(&node, "/sign-out", None, "").await;
    assert_eq!(status, StatusCode::OK);
}

/// A session's role is the one the access list gives its person now: a
/// new role counts at once, a revoke ends it, and its login goes.
///
/// Bug-catch: a session keeping the role it was begun with, a revoked
/// person's login kept on the server that revoked them, or `setUpLogin`
/// open to a write key.
#[tokio::test]
async fn a_sessions_role_is_the_access_lists_now() {
    let node = node(true, None);
    let (user, session) = signed_in(&node, "READ", "ana@example.com", true).await;
    let open = r#"mutation { openAccount(name: "Assets:Bank", date: "2026-01-02") }"#;
    let (_, body) = graphql(&node, &session, open).await;
    assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");

    let (_, body) = graphql(
        &node,
        OPERATOR,
        &format!("mutation {{ grantAccess(userId: \"{user}\", role: WRITE) {{ role }} }}"),
    )
    .await;
    assert!(body["errors"].is_null(), "{body}");
    let (_, body) = graphql(&node, &session, open).await;
    assert!(body["errors"].is_null(), "{body}");
    // A write person may not set up logins.
    let (_, body) = graphql(
        &node,
        &session,
        &format!("mutation {{ setUpLogin(userId: \"{user}\") {{ setupCode }} }}"),
    )
    .await;
    assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");

    let (_, body) = graphql(
        &node,
        OPERATOR,
        &format!("mutation {{ revokeAccess(userId: \"{user}\") }}"),
    )
    .await;
    assert!(body["errors"].is_null(), "{body}");
    let (status, _) = graphql(&node, &session, "{ me { userId } }").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, body) = graphql(&node, OPERATOR, "{ logins { userId } }").await;
    assert_eq!(body["data"]["logins"], json!([]));
}

/// Every refusal of a keyless call answers alike, a company the node does
/// not serve included, so none tells what the node holds; only a good
/// setup code learns the password's rule.
///
/// Bug-catch: a company not served answering the key check's 401 (which
/// tells it apart), or the rule judged before the code.
#[tokio::test]
async fn the_keyless_calls_refuse_alike() {
    let node = node(true, None);
    let user = person(&node, "Ana Ruiz", "WRITE").await;
    let good_code = setup_code(&node, OPERATOR, &user, "ana@example.com").await;
    let (status, body) = post(
        &node,
        "/set-password",
        None,
        &json!({ "code": good_code, "password": "short" }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(code(&body), Some("INVALID_INPUT"));

    let refused_code = [
        (
            "/set-password",
            json!({ "code": "0".repeat(32), "password": "short" }).to_string(),
        ),
        ("/set-password", "not json".to_owned()),
        (
            "/ledgers/nowhere/set-password",
            json!({ "code": good_code, "password": PASSWORD }).to_string(),
        ),
        (
            "/ledgers/NOT%20A%20NAME/set-password",
            json!({ "code": good_code, "password": PASSWORD }).to_string(),
        ),
    ];
    let mut answers = Vec::new();
    for (path, body) in &refused_code {
        answers.push(post(&node, path, None, body).await);
    }
    for answer in &answers {
        assert_eq!(answer.0, StatusCode::UNAUTHORIZED, "{answer:?}");
        assert_eq!(answer.1, answers[0].1);
    }
    assert_eq!(code(&answers[0].1), Some("SETUP_CODE_REFUSED"));

    let (status, _) = post(
        &node,
        "/set-password",
        None,
        &json!({ "code": good_code, "password": PASSWORD }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let refused_sign_in = [
        (
            "/sign-in",
            json!({ "email": "ana@example.com", "password": "wrong password!" }),
        ),
        (
            "/sign-in",
            json!({ "email": "nobody@example.com", "password": PASSWORD }),
        ),
        ("/sign-in", json!({ "email": "ana@example.com" })),
        (
            "/ledgers/nowhere/sign-in",
            json!({ "email": "ana@example.com", "password": PASSWORD }),
        ),
    ];
    let mut answers = Vec::new();
    for (path, body) in &refused_sign_in {
        answers.push(post(&node, path, None, &body.to_string()).await);
    }
    for answer in &answers {
        assert_eq!(answer.0, StatusCode::UNAUTHORIZED, "{answer:?}");
        assert_eq!(answer.1, answers[0].1);
    }
    assert_eq!(code(&answers[0].1), Some("SIGN_IN_REFUSED"));
}

/// A server that keeps no access list (signing off) signs no one in and
/// sets up no login.
///
/// Bug-catch: logins served where nothing proves who is on the access
/// list.
#[tokio::test]
async fn a_server_without_an_access_list_signs_no_one_in() {
    let node = node(false, None);
    let (status, body) = post(
        &node,
        "/sign-in",
        None,
        &json!({ "email": "ana@example.com", "password": PASSWORD }).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&body), Some("SIGN_IN_REFUSED"));
    let (_, body) = graphql(&node, OPERATOR, "{ logins { userId } }").await;
    assert_eq!(code(&body), Some("NO_ACCESS_LIST"), "{body}");
    let (_, body) = graphql(&node, OPERATOR, "{ me { allowedFields } }").await;
    let allowed = body["data"]["me"]["allowedFields"].to_string();
    assert!(!allowed.contains("setUpLogin"), "{allowed}");
}

/// The admin API's own rules: a person off the access list gets no login,
/// an email is one person's, and the cap is kept and given back.
///
/// Bug-catch: a login set up for a user id no one has.
#[tokio::test]
async fn the_admin_api_sets_up_logins_for_people_only() {
    let node = node(true, None);
    let (_, body) = graphql(
        &node,
        OPERATOR,
        "mutation { setUpLogin(userId: \"u_0000000000000000\", email: \"ana@example.com\") { setupCode } }",
    )
    .await;
    assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");

    let ana = person(&node, "Ana Ruiz", "WRITE").await;
    let ben = person(&node, "Ben Ode", "READ").await;
    setup_code(&node, OPERATOR, &ana, "ana@example.com").await;
    let (_, body) = graphql(
        &node,
        OPERATOR,
        &format!("mutation {{ setUpLogin(userId: \"{ben}\", email: \"ANA@example.com\") {{ setupCode }} }}"),
    )
    .await;
    assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");

    let (_, body) = graphql(&node, OPERATOR, "mutation { setSessionLimit(hours: 72) }").await;
    assert_eq!(body["data"]["setSessionLimit"], 72, "{body}");
    let (_, body) = graphql(&node, OPERATOR, "{ sessionLimit }").await;
    assert_eq!(body["data"]["sessionLimit"], 72);
    let (_, body) = graphql(&node, OPERATOR, "mutation { setSessionLimit(hours: -1) }").await;
    assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");
    let (_, body) = graphql(&node, OPERATOR, "mutation { setSessionLimit }").await;
    assert_eq!(body["data"]["setSessionLimit"], Value::Null, "{body}");

    let (_, body) = graphql(
        &node,
        OPERATOR,
        &format!("mutation {{ removeLogin(userId: \"{ana}\") }}"),
    )
    .await;
    assert_eq!(body["data"]["removeLogin"], true);
}

/// Signing in is charged to the strangers' per-address budget, a company
/// not served included, so guessing names or passwords costs a stranger
/// as much as a wrong key does.
///
/// Bug-catch: the keyless calls charged to no budget.
#[tokio::test]
async fn the_keyless_calls_are_charged_to_the_strangers_budget() {
    let node = node(true, None);
    let body = json!({ "email": "ana@example.com", "password": PASSWORD }).to_string();
    let mut statuses = Vec::new();
    for _ in 0..=crate::rate_limit::GRAPHQL_RATE_LIMIT {
        statuses.push(post(&node, "/ledgers/nowhere/sign-in", None, &body).await.0);
    }
    let limit = usize::try_from(crate::rate_limit::GRAPHQL_RATE_LIMIT).unwrap();
    assert!(statuses[..limit]
        .iter()
        .all(|status| *status == StatusCode::UNAUTHORIZED));
    assert_eq!(statuses[limit], StatusCode::TOO_MANY_REQUESTS);
    // The same budget as a wrong key's: spent, a GraphQL request is refused.
    let (status, _) = graphql(&node, "not a key", "{ me { role } }").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// A sign-in refused where there are no logins to check, a company not
/// served or a server with no access list, still checks a password, as a
/// refusal by a company with logins does: the time tells nothing.
///
/// Bug-catch: such a refusal answered at once, so how long a sign-in takes
/// tells which companies a server serves.
#[tokio::test]
async fn a_refused_sign_in_checks_a_password_wherever_it_is_refused() {
    let body = json!({ "email": "ana@example.com", "password": PASSWORD }).to_string();
    for (signing, path) in [
        (true, "/ledgers/nowhere/sign-in"),
        (true, "/sign-in"),
        (false, "/sign-in"),
    ] {
        let node = node(signing, None);
        let (status, asked) = crate::logins::HASHES_ASKED
            .scope(std::cell::Cell::new(0), async {
                let (status, _) = post(&node, path, None, &body).await;
                (
                    status,
                    crate::logins::HASHES_ASKED.with(std::cell::Cell::get),
                )
            })
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(asked, 1, "{signing} {path}");
    }
}
