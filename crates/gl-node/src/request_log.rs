//! One log line per HTTP request, like a Heroku router line (build-logs 009,
//! 010).
//!
//! ```text
//! INFO http: ledger=acme method=POST path=/ledgers/acme/graphql operation=AddTransaction kind=mutation fields=appendTransaction user=u_7f3a… status=200 errors=0 ms=12 client=203.0.113.9
//! ```
//!
//! [`request_log`] is the outermost layer of the node's router, outside CORS
//! and the body limit, so it sees every answer the router makes, and every
//! request gets its line: strangers' 401s, 429s, guard refusals, preflights,
//! 413s, 404s, `/health` and requests cut short included (010). A request a
//! key let through carries a [`RequestNote`] — only code behind a key attaches
//! one: the GraphQL handlers, after `authentication_middleware` or `operator_only`, and
//! `take_a_slot`'s 503 — which fills in its `user`, `operation`, `kind` and
//! `fields`; every other line says `-` for them, except that a request a key
//! let through whose answer is not the handler's (the request timeout's 504,
//! a client that hangs up) still names its `user` ([`CallerSlot`], 011 unit
//! 20).
//!
//! `operation` is the name the client gave its request, if any; `kind` and
//! `fields` are what ran: whether a query or a mutation, and the root fields
//! of the operation the schema runs ([`LogFields`], 010's follow-up), so a
//! client can neither hide nor rename it.
//! A line with a note has the target `http`; a stranger's, `http::stranger`, so
//! `RUST_LOG=…,http::stranger=off` leaves strangers out (010).
//!
//! **No budget bounds these lines** (010, the maintainer's decision): a caller
//! with no key writes one line per request it sends, as fast as it sends them.
//! That is M-41's shape, accepted for the request line
//! (`docs/audits/OUTSTANDING_TASKS_11_16.md`). What M-41 also asked for still
//! holds: every value is a constant or checked, and anything a caller chose
//! is escaped here (tracing-subscriber 0.3.23 does not escape CR or LF), so no
//! value can start a line, and the line stays under 512 bytes. Never the key,
//! a header, the body, the query text, its variables or the URL's query
//! string.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_graphql::extensions::{Extension, ExtensionContext, ExtensionFactory, NextParseQuery};
use async_graphql::parser::types::{
    DocumentOperations, ExecutableDocument, OperationType, Selection, SelectionSet,
};
use async_graphql::{ServerResult, Variables};
use axum::body::Body;
use axum::extract::State;
use axum::http::{Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use tracing::{info, warn};

use crate::access_control::{Caller, CallerIdentifier};
use crate::config::{is_valid_ledger_name, DEFAULT_LEDGER};
use crate::rate_limit::RateLimiter;

/// Most bytes of a path the line shows, after escaping (M-41's bar).
const MAXIMUM_PATH_BYTES: usize = 128;

/// Longest GraphQL operation name the line shows; a longer one is `?`.
const MAXIMUM_OPERATION_CHARS: usize = 64;

/// Most root fields a line names (010's follow-up); the rest are counted,
/// `+N`. Fewer when the line has no room for them.
const MAXIMUM_FIELDS: usize = 8;

/// A line, with the prefix tracing writes before its text, stays under this
/// (M-41's bar): the fields take what the rest leaves.
const MAXIMUM_LINE_BYTES: usize = 511;

/// The most tracing writes before a line's text: a timestamp, the level and
/// the target, `2026-11-23T23:03:14.735528Z  WARN http::stranger: ` (51
/// bytes), with room to spare.
const PREFIX_BYTES: usize = 64;

/// What a handler behind a key tells the request line (009): who asked, the
/// operation's name, what ran and the count of errors. Carried in the
/// response's extensions, so an answer nobody behind a key made carries none,
/// and its line says `operation=- kind=- fields=- user=-`.
#[derive(Clone, Debug)]
pub(crate) struct RequestNote {
    user: String,
    operation: String,
    fields: Option<FieldList>,
    errors: usize,
}

impl RequestNote {
    /// The note for a request `caller` made, named `operation_name` by its
    /// client, whose answer carried `errors` GraphQL errors.
    pub(crate) fn new(
        caller: Option<&Caller>,
        operation_name: Option<&str>,
        errors: usize,
    ) -> Self {
        RequestNote {
            user: user_field(caller).to_owned(),
            operation: operation_field(operation_name).to_owned(),
            fields: None,
            errors,
        }
    }

    /// With what ran: the root fields [`LogFields`] left in `fields` when the
    /// schema parsed the request (none, `-`, when it never parsed one).
    pub(crate) fn with_fields(mut self, fields: &RootFields) -> Self {
        self.fields = fields.found();
        self
    }

    /// Attach this note to `response`.
    pub(crate) fn attach(self, mut response: Response) -> Response {
        response.extensions_mut().insert(self);
        response
    }
}

/// Who a key let through, for the line of a request whose answer carries no
/// [`RequestNote`] (011 unit 20): the request timeout's 504, made outside the
/// handler, and a request cut short by a client that hangs up. [`request_log`]
/// puts an empty one on every request; `authentication_middleware` and
/// `operator_only` fill it once they let the caller through. Until then such
/// a line named no user and went to `http::stranger`, so the key-holders
/// filters hid the lines an operator checks before telling a client a
/// posting failed.
#[derive(Clone, Default)]
pub(crate) struct CallerSlot(Arc<std::sync::OnceLock<Caller>>);

impl CallerSlot {
    /// Note `caller` in `request`'s slot, if it has one (a router without the
    /// request line has none).
    pub(crate) fn fill(request: &Request<Body>, caller: &Caller) {
        if let Some(slot) = request.extensions().get::<CallerSlot>() {
            let _ = slot.0.set(caller.clone());
        }
    }

    /// The note for a line whose answer carries none: the caller a key let
    /// through, nothing else known.
    fn note(&self) -> Option<RequestNote> {
        self.0
            .get()
            .map(|caller| RequestNote::new(Some(caller), None, 0))
    }
}

/// What a request ran (010's follow-up): its operation's kind (`query`,
/// `mutation`, `subscription`) and its root fields — each distinct name
/// once, in the order the query has them, the field and never its alias or
/// arguments, a name the line could not show as `?` — and how many more than
/// [`MAXIMUM_FIELDS`] there were.
#[derive(Clone, Debug, Default, PartialEq)]
struct FieldList {
    kind: Option<&'static str>,
    names: Vec<String>,
    more: usize,
}

/// Where the schema's [`LogFields`] extension leaves the root fields of the
/// request it parses, for its request line: given to the request as its data
/// by the GraphQL handlers, with the operation name the client sent, which
/// picks the operation out of a query that has several.
#[derive(Clone, Default)]
pub(crate) struct RootFields {
    operation_name: Option<String>,
    found: Arc<Mutex<Option<FieldList>>>,
}

impl RootFields {
    pub(crate) fn new(operation_name: Option<&str>) -> Self {
        RootFields {
            operation_name: operation_name.map(str::to_owned),
            found: Arc::default(),
        }
    }

    fn found(&self) -> Option<FieldList> {
        self.found.lock().expect("root fields lock").clone()
    }
}

/// The schema extension that reads what a request will run, for its request
/// line: registered after `AccessControl`, so it sees the parsed query before
/// a role is judged, and a refused request's line still says what it asked.
pub(crate) struct LogFields;

impl ExtensionFactory for LogFields {
    fn create(&self) -> Arc<dyn Extension> {
        Arc::new(LogFieldsExtension)
    }
}

struct LogFieldsExtension;

#[async_graphql::async_trait::async_trait]
impl Extension for LogFieldsExtension {
    async fn parse_query(
        &self,
        context: &ExtensionContext<'_>,
        query: &str,
        variables: &Variables,
        next: NextParseQuery<'_>,
    ) -> ServerResult<ExecutableDocument> {
        let document = next.run(context, query, variables).await?;
        if let Some(slot) = context.data_opt::<RootFields>() {
            let fields = root_fields(&document, slot.operation_name.as_deref());
            *slot.found.lock().expect("root fields lock") = Some(fields);
        }
        Ok(document)
    }
}

/// The kind and root fields of the operation the schema runs from `document`
/// with `operation_name` (none, `-`, when it runs none), following
/// fragments at the root, each at most once (a fragment that spreads itself
/// is invalid, but this runs before validation).
fn root_fields(document: &ExecutableDocument, operation_name: Option<&str>) -> FieldList {
    // As `Schema::execute` picks it (async-graphql 7.2): a named operation is
    // filed under `Multiple` even alone, and runs without `operationName`
    // when it is the only one — so a client cannot hide what it runs by
    // naming its operation and not the request. None where nothing runs.
    let operation = match (&document.operations, operation_name) {
        (DocumentOperations::Single(operation), None) => Some(operation),
        (DocumentOperations::Single(_), Some(_)) => None,
        (DocumentOperations::Multiple(operations), Some(name)) => operations.get(name),
        (DocumentOperations::Multiple(operations), None) if operations.len() == 1 => {
            operations.values().next()
        }
        (DocumentOperations::Multiple(_), None) => None,
    };
    let mut fields = FieldList::default();
    if let Some(operation) = operation {
        fields.kind = Some(match operation.node.ty {
            OperationType::Query => "query",
            OperationType::Mutation => "mutation",
            OperationType::Subscription => "subscription",
        });
        let mut seen = HashSet::new();
        let mut spread = HashSet::new();
        collect_fields(
            document,
            &operation.node.selection_set.node,
            &mut spread,
            &mut seen,
            &mut fields,
        );
    }
    fields
}

fn collect_fields<'a>(
    document: &'a ExecutableDocument,
    set: &'a SelectionSet,
    spread: &mut HashSet<&'a str>,
    seen: &mut HashSet<&'a str>,
    fields: &mut FieldList,
) {
    for item in &set.items {
        match &item.node {
            Selection::Field(field) => {
                let name = field.node.name.node.as_str();
                let shown = if is_graphql_name(name) { name } else { "?" };
                if seen.insert(shown) {
                    if fields.names.len() < MAXIMUM_FIELDS {
                        fields.names.push(shown.to_owned());
                    } else {
                        fields.more += 1;
                    }
                }
            }
            Selection::FragmentSpread(fragment) => {
                let name = fragment.node.fragment_name.node.as_str();
                if spread.insert(name) {
                    if let Some(definition) = document.fragments.get(name) {
                        collect_fields(
                            document,
                            &definition.node.selection_set.node,
                            spread,
                            seen,
                            fields,
                        );
                    }
                }
            }
            Selection::InlineFragment(fragment) => collect_fields(
                document,
                &fragment.node.selection_set.node,
                spread,
                seen,
                fields,
            ),
        }
    }
}

/// The request line's state: who a client is.
#[derive(Clone)]
pub(crate) struct RequestLogState {
    /// A twin of the node's limiter, for its idea of the client (the
    /// rightmost-untrusted `X-Forwarded-For` rule, L-36, L-37, M-04).
    clients: RateLimiter,
}

impl RequestLogState {
    /// The request line for a node whose limiter is `limiter`.
    pub(crate) fn new(limiter: &RateLimiter) -> Self {
        RequestLogState {
            clients: limiter.twin(),
        }
    }
}

/// What the line knows before the request runs.
struct Head {
    ledger: String,
    method: String,
    path: String,
    client: IpAddr,
    started: Instant,
}

/// Writes the line for a request that never finished (009): the router's
/// future is dropped by a client that hangs up, and the request still gets
/// its line, with the user a key let through ([`CallerSlot`], 011 unit 20).
/// (Through 0.7.0 also by `serve_hardened`'s timeout; the timeout is now
/// inside the request line and answers 504, logged as any answer.)
struct CutShort {
    head: Option<Head>,
    caller: CallerSlot,
}

impl Drop for CutShort {
    fn drop(&mut self) {
        if let Some(head) = self.head.take() {
            write_line(&head, None, self.caller.note().as_ref());
        }
    }
}

/// The request line's middleware (009): the outermost layer of the node's
/// router.
pub(crate) async fn request_log(
    State(state): State<RequestLogState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let caller = CallerSlot::default();
    request.extensions_mut().insert(caller.clone());
    let path = request.uri().path();
    let head = Head {
        ledger: ledger_field(path),
        method: method_field(request.method()).to_owned(),
        path: escaped(path, MAXIMUM_PATH_BYTES),
        client: state.clients.client_of(&request),
        started: Instant::now(),
    };
    let mut cut_short = CutShort {
        head: Some(head),
        caller,
    };
    let response = next.run(request).await;
    if let Some(head) = cut_short.head.take() {
        let note = match response.extensions().get::<RequestNote>() {
            Some(note) => Some(note.clone()),
            None => cut_short.caller.note(),
        };
        write_line(&head, Some(response.status()), note.as_ref());
    }
    response
}

/// The level a line is written at (009 decision 3; 010: a passing `/health`
/// too is `INFO`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Information,
    Warn,
}

fn level_of(status: Option<StatusCode>) -> Level {
    match status {
        Some(status) if status.as_u16() < 400 => Level::Information,
        _ => Level::Warn,
    }
}

fn enabled(level: Level, stranger: bool) -> bool {
    match (level, stranger) {
        (Level::Information, false) => tracing::enabled!(target: "http", tracing::Level::INFO),
        (Level::Warn, false) => tracing::enabled!(target: "http", tracing::Level::WARN),
        (Level::Information, true) => {
            tracing::enabled!(target: "http::stranger", tracing::Level::INFO)
        }
        (Level::Warn, true) => tracing::enabled!(target: "http::stranger", tracing::Level::WARN),
    }
}

/// Write the line for one request. `status` is `None` for a request cut
/// short; `note` is there when a key let the request through.
///
/// A stranger's line — one without a note — has the target
/// `http::stranger` (010), so `RUST_LOG=…,http::stranger=off` leaves them out
/// and keeps the key holders'; `http=off` matches both targets (a filter's
/// target is a prefix) and leaves out every request line.
fn write_line(head: &Head, status: Option<StatusCode>, note: Option<&RequestNote>) {
    let level = level_of(status);
    let stranger = note.is_none();
    // A line the filter drops is not even formatted.
    if !enabled(level, stranger) {
        return;
    }
    let line = line(head, status, note);
    match (level, stranger) {
        (Level::Information, false) => info!(target: "http", "{line}"),
        (Level::Warn, false) => warn!(target: "http", "{line}"),
        (Level::Information, true) => info!(target: "http::stranger", "{line}"),
        (Level::Warn, true) => warn!(target: "http::stranger", "{line}"),
    }
}

/// The line's text: `ledger method path operation kind fields user status
/// errors ms client`, then `cut_short=true` for a request that never finished. The
/// fields take the room the rest leaves under [`MAXIMUM_LINE_BYTES`].
fn line(head: &Head, status: Option<StatusCode>, note: Option<&RequestNote>) -> String {
    let (operation, fields, user, errors) = match note {
        Some(note) => (
            note.operation.as_str(),
            note.fields.as_ref(),
            note.user.as_str(),
            note.errors,
        ),
        None => ("-", None, "-", 0),
    };
    let status = status.map_or_else(|| "-".to_owned(), |status| status.as_u16().to_string());
    let before = format!(
        "ledger={} method={} path={} operation={operation} kind={}",
        head.ledger,
        head.method,
        head.path,
        fields.and_then(|fields| fields.kind).unwrap_or("-"),
    );
    let mut after = format!(
        "user={user} status={status} errors={errors} ms={} client={}",
        head.started.elapsed().as_millis(),
        head.client,
    );
    if status == "-" {
        after.push_str(" cut_short=true");
    }
    let room = MAXIMUM_LINE_BYTES
        .saturating_sub(PREFIX_BYTES + before.len() + " fields= ".len() + after.len());
    format!("{before} fields={} {after}", fields_field(fields, room))
}

/// The root fields as the line shows them, in at most `room` bytes: as many
/// names as fit, then `+N` for the rest; `-` when no query was parsed, or its
/// operation had none the line could pick.
fn fields_field(fields: Option<&FieldList>, room: usize) -> String {
    let Some(fields) = fields.filter(|fields| !fields.names.is_empty()) else {
        return "-".to_owned();
    };
    let total = fields.names.len() + fields.more;
    let mut shown = String::new();
    let mut count = 0;
    for name in &fields.names {
        let left = total - count - 1;
        let tail = if left > 0 {
            format!(",+{left}").len()
        } else {
            0
        };
        let comma = usize::from(!shown.is_empty());
        if shown.len() + comma + name.len() + tail > room {
            break;
        }
        if comma == 1 {
            shown.push(',');
        }
        shown.push_str(name);
        count += 1;
    }
    let left = total - count;
    if left > 0 {
        if !shown.is_empty() {
            shown.push(',');
        }
        let _ = write!(shown, "+{left}");
    }
    shown
}

/// The ledger a path names (009): `default` for the config file's ledger's
/// routes, the name in `/ledgers/NAME/…` **percent-decoded as axum's `Path`
/// decodes it** when it is a valid ledger name — so `/ledgers/acm%65/graphql`,
/// which serves `acme`, logs `acme` — and `-` otherwise.
fn ledger_field(path: &str) -> String {
    if matches!(
        path,
        "/graphql" | "/health" | "/plaid/webhook" | "/ledger.bean"
    ) {
        return DEFAULT_LEDGER.to_owned();
    }
    let Some(rest) = path.strip_prefix("/ledgers/") else {
        return "-".to_owned();
    };
    let segment = rest.split('/').next().unwrap_or_default();
    match percent_encoding::percent_decode_str(segment).decode_utf8() {
        Ok(name) if is_valid_ledger_name(&name) => name.into_owned(),
        _ => "-".to_owned(),
    }
}

/// A standard method's name, and `?` for any other: http 1.x accepts an
/// extension method of any length up to hyper's 64 KiB head, chosen by the
/// caller.
fn method_field(method: &Method) -> &'static str {
    const STANDARD: [&str; 9] = [
        "GET", "POST", "PUT", "DELETE", "HEAD", "OPTIONS", "CONNECT", "PATCH", "TRACE",
    ];
    STANDARD
        .into_iter()
        .find(|standard| *standard == method.as_str())
        .unwrap_or("?")
}

/// The operation name a client sent when it is a GraphQL `Name` of at most
/// [`MAXIMUM_OPERATION_CHARS`], `-` when it sent none, `?` otherwise.
fn operation_field(name: Option<&str>) -> &str {
    match name {
        None | Some("") => "-",
        Some(name) if is_graphql_name(name) => name,
        Some(_) => "?",
    }
}

fn is_graphql_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= MAXIMUM_OPERATION_CHARS
        && bytes
            .next()
            .is_some_and(|first| first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

/// `operator`, the person's user id, or `-` — from the caller's identity,
/// never from a key. A user id is `u_` and 16 hex digits (64 random bits,
/// `access_list::new_user_identifier`); one of any other shape is `?`.
fn user_field(caller: Option<&Caller>) -> &str {
    match caller.map(|caller| &caller.who) {
        None => "-",
        Some(CallerIdentifier::Operator) => "operator",
        Some(CallerIdentifier::User(identifier))
            if identifier.len() <= 32
                && identifier
                    .bytes()
                    .all(|byte| byte == b'_' || byte.is_ascii_alphanumeric()) =>
        {
            identifier
        }
        Some(CallerIdentifier::User(_)) => "?",
    }
}

/// `value` with every control and whitespace character written as `\u{…}`,
/// cut to at most `maximum_bytes` on a character boundary and marked `…` when cut.
/// No escaped value can start a line, or end a field early (M-41).
pub(crate) fn escaped(value: &str, maximum_bytes: usize) -> String {
    let mut out = String::new();
    for character in value.chars() {
        if character.is_control() || character.is_whitespace() {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
        } else {
            out.push(character);
        }
        if out.len() > maximum_bytes {
            let mut cut = maximum_bytes;
            while !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
            out.push('…');
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::net::SocketAddr;
    use std::time::Duration;

    use axum::extract::ConnectInfo;
    use axum::Router;
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use super::*;
    use crate::ledgers::test_node::{hold_every_slot, node, node_with, OPERATOR};
    use crate::test_support::capture_logs;

    const READ: &str = "{ verify { ok } }";
    const PEER: [u8; 4] = [198, 51, 100, 4];

    /// A request from `peer`, with `body` as JSON (none when null).
    fn request(
        method: &str,
        path: &str,
        key: Option<&str>,
        body: Value,
        peer: [u8; 4],
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1")
            .header("content-type", "application/json");
        if let Some(key) = key {
            builder = builder.header("x-api-key", key);
        }
        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let mut request = builder.body(body).expect("request");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((peer, 40_000))));
        request
    }

    /// `request` with `X-Forwarded-For: forwarded`.
    fn forwarded(mut request: Request<Body>, forwarded: &str) -> Request<Body> {
        request
            .headers_mut()
            .insert("x-forwarded-for", forwarded.parse().expect("header value"));
        request
    }

    async fn answer(application: &Router, request: Request<Body>) -> (StatusCode, Value) {
        let response = application
            .clone()
            .oneshot(request)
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

    fn query(text: &str) -> Value {
        json!({ "query": text })
    }

    /// The request lines (targets `http` and `http::stranger`) in `logged`.
    fn http_lines(logged: &str) -> Vec<&str> {
        logged
            .lines()
            .filter(|line| line.contains(" http: ") || line.contains(" http::stranger: "))
            .collect()
    }

    /// A read key on `acme`, granted by the operator.
    async fn read_key(application: &Router) -> String {
        let (status, body) = answer(
            application,
            request(
                "POST",
                "/ledgers/acme/graphql",
                Some(OPERATOR),
                query(r#"mutation { grantAccess(name: "Ana Ruiz", role: READ) { key } }"#),
                [127, 0, 0, 1],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["grantAccess"]["key"]
            .as_str()
            .unwrap_or_else(|| panic!("a key in {body}"))
            .to_owned()
    }

    fn trusting_loopback() -> RateLimiter {
        RateLimiter::graphql().with_trusted_proxies(HashSet::from([IpAddr::from([127, 0, 0, 1])]))
    }

    /// 009: a read key's query on `acme` writes one `INFO` line naming the
    /// ledger, the method, the path, the operation, the person's user id, the
    /// status, the error count, the time taken and the client — and nothing
    /// after the client.
    ///
    /// Bug-catch: remove the layer from the node's router (NL-R1) and there is
    /// no line; stop `graphql_handler` attaching its note (NL-R2) and the line
    /// says `operation=- kind=- fields=- user=-`.
    #[tokio::test]
    async fn a_keyed_request_logs_one_line_with_ledger_user_operation_and_status() {
        let (_directory, application, _, _, _) = node();
        let key = read_key(&application).await;
        let ((status, body), logged) = capture_logs(
            "info",
            answer(
                &application,
                request(
                    "POST",
                    "/ledgers/acme/graphql",
                    Some(&key),
                    json!({ "query": "query Books { verify { ok } }", "operationName": "Books" }),
                    PEER,
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        let line = lines[0];
        let start = " INFO http: ledger=acme method=POST path=/ledgers/acme/graphql \
                     operation=Books kind=query fields=verify user=u_";
        let user = line.split_once(start).unwrap_or_else(|| panic!("{line}")).1;
        let (identifier, rest) = user.split_once(' ').expect("fields after the user");
        assert_eq!(identifier.len(), 16, "{line}");
        assert!(
            identifier.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{line}"
        );
        assert!(rest.starts_with("status=200 errors=0 ms="), "{line}");
        assert!(rest.ends_with(" client=198.51.100.4"), "{line}");
    }

    /// 010's follow-up: `fields` says what ran, whatever the client named it —
    /// a request that names no operation, two aliases of one field (once),
    /// the operation `operationName` picks out of two, fields in fragments at
    /// the root, a field the schema does not have (it ran nothing, and the
    /// line says what was asked), more than eight (`+N`), and an operation
    /// named in the query alone, which runs; `-` where nothing runs — a query
    /// that does not parse, an `operationName` it does not have, two
    /// operations and no name.
    ///
    /// Bug-catch: leave `LogFields` off the ledgers' schema (NL-R23) and every
    /// line says `fields=-`; log the alias (NL-R25) and `fields=a,b`; drop the
    /// cap (NL-R26) and the eleven names are all on the line; ignore
    /// `operationName` (NL-R29), follow no fragment (NL-R30), or take only an
    /// unnamed operation without one (NL-R31) — a client hides what it runs
    /// by naming its query and not its request — and that line is wrong;
    /// show no kind (NL-R33) and no line says `kind=query`.
    #[tokio::test]
    async fn fields_say_what_ran_whatever_the_client_named_it() {
        let (_directory, application, _, _, _) = node();
        let sent = [
            json!({ "query": "{ verify { ok } accounts { name } }" }),
            json!({ "query": "{ a: verify { ok } b: verify { ok } }" }),
            json!({
                "query": "query First { verify { ok } } query Second { accounts { name } }",
                "operationName": "Second",
            }),
            json!({
                "query": "{ ...Books ... on QueryRoot { verify { ok } } } \
                          fragment Books on QueryRoot { journal { txid } }",
            }),
            json!({ "query": "{ fooBar }" }),
            json!({ "query": format!(
                "{{ {} }}",
                (0..11).map(|number| format!("f{number}")).collect::<Vec<_>>().join(" ")
            ) }),
            json!({ "query": "{ verify " }),
            json!({ "query": "query Books { verify { ok } }" }),
            json!({ "query": "{ verify { ok } }", "operationName": "Nope" }),
            json!({ "query": "query A { verify { ok } } query B { accounts { name } }" }),
        ];
        let ((), logged) = capture_logs("info", async {
            for body in &sent {
                answer(
                    &application,
                    request("POST", "/graphql", Some(OPERATOR), body.clone(), PEER),
                )
                .await;
            }
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), sent.len(), "{logged}");
        let expected = [
            " operation=- kind=query fields=verify,accounts user=operator status=200 errors=0 ",
            " operation=- kind=query fields=verify user=operator status=200 errors=0 ",
            " operation=Second kind=query fields=accounts user=operator status=200 errors=0 ",
            " operation=- kind=query fields=journal,verify user=operator status=200 errors=0 ",
            " operation=- kind=query fields=fooBar user=operator status=200 errors=1 ",
            " operation=- kind=query fields=f0,f1,f2,f3,f4,f5,f6,f7,+3 user=operator ",
            " operation=- kind=- fields=- user=operator status=200 errors=1 ",
            " operation=- kind=query fields=verify user=operator status=200 errors=0 ",
            " operation=Nope kind=- fields=- user=operator status=200 errors=1 ",
            " operation=- kind=- fields=- user=operator status=200 errors=1 ",
        ];
        for (line, expected) in lines.iter().zip(expected) {
            assert!(line.contains(expected), "{expected:?} in {line}");
        }
    }

    /// 010's follow-up: a request the caller's role does not allow still says
    /// what it asked — a read key's `openAccount` is refused, and its line
    /// says `kind=mutation fields=openAccount errors=1`.
    ///
    /// Bug-catch: read the fields after `AccessControl` judges the role
    /// (`LogFields` registered before it, NL-R28) and a refused write says
    /// `fields=-`: the attempt leaves no trace of what it was; call every
    /// operation a query (NL-R32) and a refused write reads as a read.
    #[tokio::test]
    async fn a_refused_request_still_says_what_it_asked() {
        let (_directory, application, _, _, _) = node();
        let key = read_key(&application).await;
        let ((status, body), logged) = capture_logs(
            "info",
            answer(
                &application,
                request(
                    "POST",
                    "/ledgers/acme/graphql",
                    Some(&key),
                    query(r#"mutation { openAccount(name: "Assets:Cash", date: "2026-01-01") }"#),
                    PEER,
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["errors"].is_array(), "refused: {body}");
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(
            lines[0].contains(" operation=- kind=mutation fields=openAccount user=u_"),
            "{logged}"
        );
        assert!(lines[0].contains(" status=200 errors=1 "), "{logged}");
    }

    /// 010: every request writes its own line, a stranger's too — wrong
    /// keys until the budget answers 429, a guard refusal, a preflight, a 413,
    /// a 404 and a 405 — in order, each with its status and its level, and
    /// none of them summarized (`suppressed=`).
    ///
    /// Bug-catch: leave out a request without a note (NL-R17) and only the
    /// requests a key let through are in the log.
    #[tokio::test]
    async fn every_request_logs_a_line_of_its_own_strangers_included() {
        let (_directory, application, _, _, _) = node();
        let (expected, logged) = capture_logs("info", async {
            let mut expected = Vec::new();
            let mut ask = |request: Request<Body>, status: StatusCode| {
                expected.push(status);
                let application = application.clone();
                async move {
                    let (answered, body) = answer(&application, request).await;
                    assert_eq!(answered, status, "{body}");
                }
            };
            for _ in 0..crate::rate_limit::GRAPHQL_RATE_LIMIT {
                let wrong = request(
                    "POST",
                    "/ledgers/acme/graphql",
                    Some("wrong"),
                    query(READ),
                    PEER,
                );
                ask(wrong, StatusCode::UNAUTHORIZED).await;
            }
            let spent = request("POST", "/ledgers/acme/graphql", None, query(READ), PEER);
            ask(spent, StatusCode::TOO_MANY_REQUESTS).await;
            let mut foreign = request("POST", "/graphql", None, query(READ), PEER);
            foreign
                .headers_mut()
                .insert("host", "evil.example".parse().expect("host"));
            ask(foreign, StatusCode::FORBIDDEN).await;
            let mut preflight = request("OPTIONS", "/graphql", None, Value::Null, PEER);
            preflight
                .headers_mut()
                .insert("origin", "https://app.example".parse().expect("origin"));
            preflight.headers_mut().insert(
                "access-control-request-method",
                "POST".parse().expect("method"),
            );
            ask(preflight, StatusCode::OK).await;
            let mut large = request("POST", "/graphql", Some(OPERATOR), Value::Null, PEER);
            *large.body_mut() = Body::from(vec![b' '; 2 * 1024 * 1024 + 1]);
            large.headers_mut().insert(
                "content-length",
                (2 * 1024 * 1024 + 1).to_string().parse().expect("length"),
            );
            ask(large, StatusCode::PAYLOAD_TOO_LARGE).await;
            ask(
                request("GET", "/nowhere", None, Value::Null, PEER),
                StatusCode::NOT_FOUND,
            )
            .await;
            ask(
                request("GET", "/ledgers/acme/graphql", None, Value::Null, PEER),
                StatusCode::METHOD_NOT_ALLOWED,
            )
            .await;
            expected
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), expected.len(), "{logged}");
        for (line, status) in lines.iter().zip(&expected) {
            let level = if status.as_u16() < 400 {
                " INFO"
            } else {
                " WARN"
            };
            assert!(
                line.contains(&format!("{level} http::stranger: ")),
                "{line}"
            );
            assert!(
                line.contains(&format!(" user=- status={} ", status.as_u16())),
                "{line}"
            );
            assert!(line.ends_with(" client=198.51.100.4"), "{line}");
        }
        assert!(
            lines.iter().all(|line| !line.contains("suppressed=")),
            "{logged}"
        );
    }

    /// 009, H-01, L-23: the log never carries the key, a variable's value, the
    /// query text or a URL's query string — at the default filter with the
    /// request line fully on, for a keyed request and a stranger's alike.
    ///
    /// Bug-catch: log `uri` instead of `uri.path()` (NL-R8) and the query
    /// string, `?api_key=…` included, is in the line.
    #[tokio::test]
    async fn the_log_never_carries_the_key_the_variables_the_query_or_a_query_string() {
        let (_directory, application, _, _, _) = node();
        let key = read_key(&application).await;
        let ((), logged) = capture_logs("info,http=trace", async {
            let keyed = request(
                "POST",
                "/ledgers/acme/graphql?api_key=QUERY-STRING-SECRET",
                Some(&key),
                json!({
                    "query": "query Books($name: String) { QUERYTEXTMARKER: verify { ok } }",
                    "operationName": "Books",
                    "variables": { "name": "VARIABLE-VALUE-SECRET" },
                }),
                PEER,
            );
            assert_eq!(answer(&application, keyed).await.0, StatusCode::OK);
            let stranger = request(
                "GET",
                "/graphql?query=STRANGER-QUERY-SECRET",
                Some(OPERATOR),
                Value::Null,
                [203, 0, 113, 9],
            );
            assert_eq!(
                answer(&application, stranger).await.0,
                StatusCode::METHOD_NOT_ALLOWED
            );
        })
        .await;
        assert_eq!(http_lines(&logged).len(), 2, "{logged}");
        for secret in [
            key.as_str(),
            OPERATOR,
            "QUERY-STRING-SECRET",
            "VARIABLE-VALUE-SECRET",
            "QUERYTEXTMARKER",
            "STRANGER-QUERY-SECRET",
            "api_key",
        ] {
            assert!(!logged.contains(secret), "{secret} in {logged}");
        }
    }

    /// 009, M-04, L-36, L-37: behind a trusted proxy the line's `client` is
    /// the address the proxy forwarded (the rightmost one it did not write
    /// itself); from a peer not in `trustedProxies` it is the peer, whatever
    /// `X-Forwarded-For` it sends.
    ///
    /// Bug-catch: take `client` from the TCP peer (NL-R3) and every client
    /// behind the installer's Caddy is `127.0.0.1`.
    #[tokio::test]
    async fn the_client_is_the_forwarded_address_only_behind_a_trusted_proxy() {
        let (_directory, application, _, _, _) = node_with(trusting_loopback());
        let ((), logged) = capture_logs("info", async {
            let behind = forwarded(
                request(
                    "POST",
                    "/graphql",
                    Some(OPERATOR),
                    query(READ),
                    [127, 0, 0, 1],
                ),
                "198.51.100.77, 203.0.113.9",
            );
            assert_eq!(answer(&application, behind).await.0, StatusCode::OK);
            let direct = forwarded(
                request("POST", "/graphql", Some(OPERATOR), query(READ), PEER),
                "203.0.113.50",
            );
            assert_eq!(answer(&application, direct).await.0, StatusCode::OK);
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 2, "{logged}");
        assert!(lines[0].ends_with(" client=203.0.113.9"), "{logged}");
        assert!(lines[1].ends_with(" client=198.51.100.4"), "{logged}");
    }

    /// 009, 010, M-04: behind one proxy, each stranger's request is logged
    /// with the address the proxy forwarded, not the proxy's own, which is
    /// every client's TCP peer — one line per request.
    ///
    /// Bug-catch: take `client` from the TCP peer (NL-R3) and every stranger
    /// behind the installer's Caddy is `127.0.0.1`.
    #[tokio::test]
    async fn strangers_behind_one_proxy_are_logged_with_their_forwarded_address() {
        let (_directory, application, _, _, _) = node_with(trusting_loopback());
        let ((), logged) = capture_logs("info", async {
            for client in ["203.0.113.1", "203.0.113.2", "203.0.113.1", "203.0.113.2"] {
                let wrong = forwarded(
                    request(
                        "POST",
                        "/graphql",
                        Some("wrong"),
                        query(READ),
                        [127, 0, 0, 1],
                    ),
                    client,
                );
                assert_eq!(
                    answer(&application, wrong).await.0,
                    StatusCode::UNAUTHORIZED
                );
            }
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 4, "{logged}");
        for (line, client) in
            lines
                .iter()
                .zip(["203.0.113.1", "203.0.113.2", "203.0.113.1", "203.0.113.2"])
        {
            assert!(line.ends_with(&format!(" client={client}")), "{logged}");
        }
    }

    /// 009, M-41: a control character a caller chose never reaches a line —
    /// an operation name carrying a newline is written `?`, and a path's
    /// control and whitespace characters (which `http` would not parse, but
    /// the escaping does not rely on that) are written `\u{…}`.
    ///
    /// Bug-catch: log the operation name unchecked (NL-R4) and the newline
    /// starts a forged line; leave the escaping to tracing (NL-R9), which
    /// does not escape CR or LF, and the path's newline does.
    #[tokio::test]
    async fn a_control_character_in_a_path_or_operation_name_cannot_start_a_line() {
        let (_directory, application, _, _, _) = node();
        let forged = "INFO http: ledger=acme forged";
        let ((), logged) = capture_logs("info", async {
            let named = request(
                "POST",
                "/graphql",
                Some(OPERATOR),
                json!({ "query": READ, "operationName": format!("Books\n{forged}") }),
                PEER,
            );
            answer(&application, named).await;
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(lines[0].contains(" operation=? "), "{logged}");
        assert!(!logged.contains(forged), "{logged}");

        let raw = "/x\ny\r\tz\u{2028}\u{85}\u{1b}[31m";
        let shown = escaped(raw, MAXIMUM_PATH_BYTES);
        assert_eq!(shown, "/x\\u{a}y\\u{d}\\u{9}z\\u{2028}\\u{85}\\u{1b}[31m");
        let head = Head {
            ledger: "-".to_owned(),
            method: "GET".to_owned(),
            path: shown,
            client: IpAddr::from(PEER),
            started: Instant::now(),
        };
        let text = line(&head, Some(StatusCode::NOT_FOUND), None);
        assert!(
            !text
                .chars()
                .any(|character| character.is_control()
                    || character.is_whitespace() && character != ' '),
            "{text:?}"
        );
    }

    /// 009, M-41: every line stays under 512 bytes, with the longest path,
    /// operation name, ledger name, method and fields (010) a caller can send.
    ///
    /// Bug-catch: log the method as sent (NL-R11) and a 10,000-byte
    /// extension method is a 10,000-byte line; give the fields no room limit
    /// (NL-R27) and eight 63-byte fields make a line of about 750 bytes.
    #[tokio::test]
    async fn every_line_is_under_512_bytes() {
        let (_directory, application, _, _, _) = node();
        let ((), logged) = capture_logs("info", async {
            let long_path = format!("/{}", "a".repeat(10_000));
            answer(
                &application,
                request("GET", &long_path, None, Value::Null, [203, 0, 113, 1]),
            )
            .await;
            let long_name = format!("/ledgers/{}/graphql", "z".repeat(40));
            answer(
                &application,
                request("POST", &long_name, None, query(READ), [203, 0, 113, 2]),
            )
            .await;
            for name in ["B".repeat(64), "B".repeat(10_000)] {
                let named = request(
                    "POST",
                    "/graphql",
                    Some(OPERATOR),
                    json!({ "query": READ, "operationName": name }),
                    [203, 0, 113, 3],
                );
                answer(&application, named).await;
            }
            // The longest operation name, and twenty of the longest fields
            // (010's follow-up): the fields take what room is left.
            let operation = "B".repeat(64);
            let fields: Vec<String> = (0..20)
                .map(|number| format!("f{number:02}{}", "x".repeat(60)))
                .collect();
            let crowded = request(
                "POST",
                "/graphql",
                Some(OPERATOR),
                json!({
                    "query": format!("query {operation} {{ {} }}", fields.join(" ")),
                    "operationName": operation,
                }),
                [203, 0, 113, 5],
            );
            answer(&application, crowded).await;
            let method = "X".repeat(10_000);
            answer(
                &application,
                request(&method, "/graphql", None, Value::Null, [203, 0, 113, 4]),
            )
            .await;
        })
        .await;
        assert_eq!(http_lines(&logged).len(), 6, "{logged}");
        for line in logged.lines() {
            assert!(line.len() < 512, "{} bytes: {line}", line.len());
        }
        let crowded = logged
            .lines()
            .find(|line| line.contains(" client=203.0.113.5"))
            .unwrap_or_else(|| panic!("{logged}"));
        assert!(
            crowded.contains(&format!(" fields=f00{},", "x".repeat(60))) && crowded.contains(",+"),
            "some fields, then the count of the rest: {crowded}"
        );
        assert!(
            logged.contains(&format!(" operation={} ", "B".repeat(64))),
            "{logged}"
        );
        assert!(logged.contains(" method=? "), "{logged}");
    }

    /// 009: `/ledgers/acm%65/graphql` is served by `acme` (axum's `Path`
    /// decodes it), so its line says `ledger=acme`: a percent-encoded name
    /// cannot hide from `openledger logs acme`.
    ///
    /// Bug-catch: take the name from the raw path (NL-R13) and the line says
    /// `ledger=-`.
    #[tokio::test]
    async fn a_percent_encoded_ledger_name_logs_as_the_ledger_it_serves() {
        let (_directory, application, _, _, _) = node();
        let ((status, body), logged) = capture_logs(
            "info",
            answer(
                &application,
                request(
                    "POST",
                    "/ledgers/acm%65/graphql",
                    Some(OPERATOR),
                    query(READ),
                    PEER,
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(
            lines[0].contains(" http: ledger=acme method=POST path=/ledgers/acm%65/graphql "),
            "{logged}"
        );
    }

    /// 009: a key holder's 503 `LEDGER_BUSY` is logged naming them — "the
    /// app is slow".
    ///
    /// Bug-catch: drop `take_a_slot`'s note (NL-R16) and the 503's line says
    /// `user=-`.
    #[tokio::test]
    async fn a_busy_ledger_logs_the_key_holders_503_in_full() {
        let (_directory, application, _, _, ledgers) = node();
        let _held = hold_every_slot(&ledgers, "acme").await;
        let ((status, _), logged) = capture_logs(
            "info",
            answer(
                &application,
                request(
                    "POST",
                    "/ledgers/acme/graphql",
                    Some(OPERATOR),
                    query(READ),
                    PEER,
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(
            lines[0].contains(" WARN http: ledger=acme method=POST path=/ledgers/acme/graphql operation=- kind=- fields=- user=operator status=503 "),
            "{logged}"
        );
        assert!(!lines[0].contains("suppressed="), "{logged}");
    }

    /// 009, M-13: a request whose answer is never sent — a client hanging
    /// up drops the router's future — still writes its line, `status=-
    /// cut_short=true`, and (011 unit 20) names the user a key let through,
    /// a key holder's line. (The request timeout answers 504 since 011 unit
    /// 20: `a_timed_out_request_is_answered_504_a_browser_can_read`.)
    ///
    /// Bug-catch: remove the drop guard (NL-R10) and a request cut short
    /// leaves no trace; leave the caller's slot empty (WU-R182) and it is a
    /// stranger's line, hidden by the key-holders filters.
    #[tokio::test]
    async fn a_request_cut_short_still_logs_a_line() {
        let (_directory, application, _, acme, _) = node();
        let held = acme.write().await;
        let ((), logged) = capture_logs("info", async {
            let waiting = answer(
                &application,
                request(
                    "POST",
                    "/ledgers/acme/graphql",
                    Some(OPERATOR),
                    query(READ),
                    PEER,
                ),
            );
            let gave_up = tokio::time::timeout(Duration::from_millis(300), waiting).await;
            assert!(gave_up.is_err(), "the query waits on the ledger's lock");
        })
        .await;
        drop(held);
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(
            lines[0].contains(" WARN http: ledger=acme method=POST path=/ledgers/acme/graphql operation=- kind=- fields=- user=operator status=- "),
            "{logged}"
        );
        assert!(lines[0].ends_with(" cut_short=true"), "{logged}");
    }

    /// 011 unit 20 (the UI's item 20): a request that runs past the request
    /// timeout, from a page on an allowed `Origin`, is answered `504` (not
    /// 408, which browsers resend unseen) with the CORS header of any other
    /// answer and a GraphQL refusal body, code `REQUEST_TIMEOUT`, and its
    /// request line is the key holder's, `user=operator status=504`. Before,
    /// the timeout wrapped the router outside CORS and the request line: an
    /// empty 408 the browser blocked, logged as a stranger's, cut short.
    ///
    /// Bug-catch: the timeout outside CORS (WU-R179), the empty answer
    /// (WU-R180), no timeout in the application (WU-R181), the caller's
    /// slot left empty (WU-R182), a 408 (WU-R183).
    #[tokio::test]
    async fn a_timed_out_request_is_answered_504_a_browser_can_read() {
        const ORIGIN: &str = "https://books.example";
        let (_directory, _, _, acme, ledgers) = node();
        let configuration: crate::config::NodeConfiguration = serde_json::from_value(json!({
            "ledgerPath": "./data/ledger.bean",
            "cors": { "allowedOrigins": [ORIGIN] },
        }))
        .expect("configuration");
        let application = crate::build_application_with_limiter(
            ledgers,
            crate::request_guard::RequestGuardState {
                allowed_hosts: std::sync::Arc::new(["127.0.0.1".to_owned()].into()),
                allowed_origins: std::sync::Arc::new([ORIGIN.to_owned()].into()),
                tls_terminated: false,
            },
            configuration.cors_layer(),
            false,
            crate::rate_limit::RateLimiter::graphql(),
            None,
            Duration::from_millis(300),
        );
        let held = acme.write().await;
        let (response, logged) = capture_logs("info", async {
            let mut waiting = request(
                "POST",
                "/ledgers/acme/graphql",
                Some(OPERATOR),
                query(READ),
                PEER,
            );
            waiting
                .headers_mut()
                .insert("origin", ORIGIN.parse().expect("header value"));
            let answered = tokio::time::timeout(
                Duration::from_secs(10),
                application.clone().oneshot(waiting),
            )
            .await
            .expect("the request timeout answers the request");
            answered.expect("response")
        })
        .await;
        drop(held);
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(
            response
                .headers()
                .get("access-control-allow-origin")
                .map(|value| value.to_str().expect("text")),
            Some(ORIGIN),
            "the 504 carries the CORS header a browser needs"
        );
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let body: Value = serde_json::from_slice(&bytes).expect("a JSON body");
        assert_eq!(
            body["errors"][0]["extensions"]["code"], "REQUEST_TIMEOUT",
            "{body}"
        );
        assert_eq!(
            body["errors"][0]["message"],
            crate::http_server::REQUEST_TIMEOUT_MESSAGE,
            "{body}"
        );
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(lines[0].contains(" WARN http: "), "{logged}");
        assert!(lines[0].contains(" user=operator status=504 "), "{logged}");
        assert!(!lines[0].contains("cut_short"), "{logged}");
    }

    /// 010 (reverses 009's decision 1): a `/health` that answers 200 is
    /// written at `INFO`, like every answer below 400 — so it shows at the
    /// default filter — once per request, a ledger's `/health` too.
    ///
    /// Bug-catch: leave a passing `/health` out (NL-R18) and the probes,
    /// Docker's among them, never show.
    #[tokio::test]
    async fn a_passing_health_check_logs_at_information() {
        let (_directory, application, _, _, _) = node();
        let ((), logged) = capture_logs(crate::DEFAULT_LOG_FILTER, async {
            for _ in 0..2 {
                let health = request("GET", "/health", None, Value::Null, PEER);
                assert_eq!(answer(&application, health).await.0, StatusCode::OK);
            }
            let named = request(
                "GET",
                "/ledgers/acme/health",
                Some(OPERATOR),
                Value::Null,
                PEER,
            );
            assert_eq!(answer(&application, named).await.0, StatusCode::OK);
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 3, "{logged}");
        for line in &lines[..2] {
            assert!(
                line.contains(" INFO http::stranger: ledger=default method=GET path=/health operation=- kind=- fields=- user=- status=200 "),
                "{logged}"
            );
        }
        assert!(
            lines[2].contains(
                " INFO http::stranger: ledger=acme method=GET path=/ledgers/acme/health "
            ),
            "{logged}"
        );
    }

    /// 009, decision 3: `INFO` for an answer below 400, `WARN` for 4xx and
    /// 5xx — so a warning with target `http` or `http::stranger` is a refused
    /// or failed request.
    ///
    /// Bug-catch: write a key holder's warnings at `INFO` (NL-R15), or a
    /// stranger's (NL-R19), and a refusal reads as a success.
    #[tokio::test]
    async fn the_level_follows_the_status() {
        let (_directory, application, _, _, ledgers) = node();
        let ((), logged) = capture_logs("info", async {
            let read = request("POST", "/graphql", Some(OPERATOR), query(READ), PEER);
            assert_eq!(answer(&application, read).await.0, StatusCode::OK);
            let wrong = request(
                "POST",
                "/graphql",
                Some("wrong"),
                query(READ),
                [203, 0, 113, 9],
            );
            assert_eq!(
                answer(&application, wrong).await.0,
                StatusCode::UNAUTHORIZED
            );
            let _held = hold_every_slot(&ledgers, "acme").await;
            let busy = request(
                "POST",
                "/ledgers/acme/graphql",
                Some(OPERATOR),
                query(READ),
                PEER,
            );
            assert_eq!(
                answer(&application, busy).await.0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        })
        .await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 3, "{logged}");
        assert!(
            lines[0].contains(" INFO http: ") && lines[0].contains(" status=200 "),
            "{logged}"
        );
        assert!(
            lines[1].contains(" WARN http::stranger: ") && lines[1].contains(" status=401 "),
            "{logged}"
        );
        assert!(
            lines[2].contains(" WARN http: ") && lines[2].contains(" status=503 "),
            "{logged}"
        );
    }

    /// 010: a stranger's line has the target `http::stranger`, a key
    /// holder's `http` — so `http::stranger=off` leaves out only strangers',
    /// and `http=off` (a filter's target is a prefix) leaves out both.
    ///
    /// Bug-catch: write a stranger's line under `http` (NL-R20) and
    /// `http::stranger=off` cannot leave it out.
    #[tokio::test]
    async fn stranger_lines_can_be_turned_off_alone() {
        let (_directory, application, _, _, _) = node();
        let both = || async {
            let keyed = request("POST", "/graphql", Some(OPERATOR), query(READ), PEER);
            assert_eq!(answer(&application, keyed).await.0, StatusCode::OK);
            let wrong = request("POST", "/graphql", Some("wrong"), query(READ), PEER);
            assert_eq!(
                answer(&application, wrong).await.0,
                StatusCode::UNAUTHORIZED
            );
        };
        let ((), logged) = capture_logs(crate::DEFAULT_LOG_FILTER, both()).await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 2, "{logged}");
        assert!(
            lines[0].contains(" INFO http: ") && lines[0].contains(" user=operator "),
            "{logged}"
        );
        assert!(
            lines[1].contains(" WARN http::stranger: ") && lines[1].contains(" status=401 "),
            "{logged}"
        );

        let ((), logged) = capture_logs("info,http::stranger=off", both()).await;
        let lines = http_lines(&logged);
        assert_eq!(lines.len(), 1, "{logged}");
        assert!(
            lines[0].contains(" INFO http: ") && lines[0].contains(" user=operator "),
            "{logged}"
        );

        let ((), logged) = capture_logs("info,http=off", both()).await;
        assert!(http_lines(&logged).is_empty(), "{logged}");
    }

    /// 011 unit 8a: the `default` company's download at `/ledger.bean` logs
    /// its company, as `/graphql` does; a named company's logs its name.
    ///
    /// Bug-catch: WU-R237 (`/ledger.bean` logged as no company).
    #[test]
    fn a_download_logs_its_company() {
        assert_eq!(super::ledger_field("/ledger.bean"), "default");
        assert_eq!(super::ledger_field("/ledgers/acme/ledger.bean"), "acme");
    }
}
