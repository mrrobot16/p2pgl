//! The `gl-node` binary itself, run the way an operator runs it.
//!
//! Every other test calls the code in-process. These start the built binary as
//! a child process, from a fresh directory, with its config in `GL_NODE_CONFIG`
//! and its API key in `GL_NODE_API_KEY`, and talk to it over HTTP — so they
//! cover what only the binary does: `main`'s wiring, the `--version` and
//! `--health-check` flags (the Docker `HEALTHCHECK`), key creation, the
//! `SIGTERM` shutdown and a restart from the files it left (docs/RELEASE.md).
//!
//! The node runs as the production template has it — auth, signing and P2P on —
//! but binds its API to 127.0.0.1 and runs P2P with relays off and no peers, so
//! it dials nothing and nothing leaves the machine.
//!
//! `cargo test --release` runs them against the release build; `release.sh`
//! does, and also sets `GL_NODE_PREVIOUS_BINARY` for the upgrade rehearsal.

use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PREVIOUS_BINARY_VARIABLE: &str = "GL_NODE_PREVIOUS_BINARY";

fn this_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_gl-node"))
}

fn random_hexadecimal(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut buffer))
        .expect("read /dev/urandom");
    hex::encode(buffer)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free loopback port")
        .port()
}

/// Connect to the node on loopback, retrying a refused or stalled connect for
/// up to 90 s. Nothing is sent before the connection exists, so a retry never
/// repeats a request. The bound matters on a dev Mac whose security software
/// holds new connections from freshly built binaries for up to a minute; a
/// plain `connect` waits that out in one call, a 3 s attempt retries past it.
fn connect(port: u16) -> Result<TcpStream, String> {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        match TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
            Ok(stream) => return Ok(stream),
            Err(error) if Instant::now() > deadline => return Err(error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                return Err(error.to_string())
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// One HTTP/1.1 exchange on loopback: `(status, body)`, or why there was none.
fn http(
    port: u16,
    path: &str,
    api_key: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let mut stream = connect(port)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|error| error.to_string())?;
    let method = if body.is_some() { "POST" } else { "GET" };
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(key) = api_key {
        request.push_str(&format!("X-Api-Key: {key}\r\n"));
    }
    let payload = body.unwrap_or("");
    if body.is_some() {
        request.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        ));
    }
    request.push_str("\r\n");
    request.push_str(payload);
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| error.to_string())?;
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("no end of response head")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or("no status code")?;
    let content = &raw[split + 4..];
    let content = if head.contains("transfer-encoding: chunked") {
        dechunk(content)
    } else {
        content.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&content).into_owned()))
}

fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(line_end) = rest.windows(2).position(|window| window == b"\r\n") {
        let size_text = String::from_utf8_lossy(&rest[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .unwrap_or(0);
        rest = &rest[line_end + 2..];
        if size == 0 || rest.len() < size {
            break;
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest.get(size + 2..).unwrap_or(&[]);
    }
    out
}

/// A gl-node child process in its own directory, killed on drop whatever the
/// test does.
struct Node {
    binary: PathBuf,
    directory: PathBuf,
    port: u16,
    api_key: String,
    child: Option<Child>,
}

impl Node {
    fn new(binary: PathBuf, directory: &Path) -> Self {
        let port = free_port();
        let configuration = json!({
            // Relative: a node refuses a ledgerPath outside its working directory.
            "ledgerPath": "ledger.bean",
            "bindAddress": "127.0.0.1",
            "port": port,
            "graphiql": false,
            "auth": { "enabled": true, "apiKey": "" },
            "signing": { "enabled": true },
            // P2P on, as in production: only then does a node create its key on
            // first boot (a signing-only node must be given one).
            "p2p": {
                "enabled": true,
                "relayMode": "disabled",
                "bootstrapEndpointIds": [],
                "swarmTopic": format!("shipped-binary/{}", random_hexadecimal(8)),
                "meshId": format!("shipped-binary-{}", random_hexadecimal(16)),
            },
        });
        std::fs::write(
            directory.join("gl-node.config.json"),
            configuration.to_string(),
        )
        .expect("write config");
        Node {
            binary,
            directory: directory.to_owned(),
            port,
            api_key: random_hexadecimal(32),
            child: None,
        }
    }

    fn command(&self, binary: &Path) -> Command {
        let mut command = Command::new(binary);
        command
            .current_dir(&self.directory)
            .env("GL_NODE_CONFIG", self.directory.join("gl-node.config.json"))
            .env("GL_NODE_API_KEY", &self.api_key)
            .env_remove("RUST_LOG");
        command
    }

    fn log(&self, label: &str) -> String {
        std::fs::read_to_string(self.directory.join(format!("{label}.log"))).unwrap_or_default()
    }

    /// Start and wait for `/health` to answer ok; on failure, the boot log.
    fn start(&mut self, label: &str) -> Result<(), String> {
        let log = File::create(self.directory.join(format!("{label}.log"))).expect("create log");
        let child = self
            .command(&self.binary)
            .stdout(log.try_clone().expect("clone log"))
            .stderr(log)
            .spawn()
            .expect("spawn gl-node");
        self.child = Some(child);
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            if let Some(status) = self
                .child
                .as_mut()
                .and_then(|child| child.try_wait().ok().flatten())
            {
                self.child = None;
                return Err(format!(
                    "exited during boot ({status}):\n{}",
                    self.log(label)
                ));
            }
            if let Ok((200, body)) = http(self.port, "/health", None, None) {
                if body.contains("\"status\":\"ok\"") {
                    return Ok(());
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        self.kill();
        Err(format!(
            "/health never answered within 120 s:\n{}",
            self.log(label)
        ))
    }

    /// `SIGTERM`, as `docker stop` and systemd send it, and wait for the exit.
    fn stop(&mut self) -> ExitStatus {
        let mut child = self.child.take().expect("a running node");
        Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .expect("run kill");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().expect("wait for gl-node") {
                return status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("gl-node did not exit within 30 s of SIGTERM");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn graphql_with(&self, query: &str, api_key: Option<&str>) -> (u16, Value) {
        let body = json!({ "query": query }).to_string();
        match http(self.port, "/graphql", api_key, Some(&body)) {
            Ok((status, text)) => (
                status,
                serde_json::from_str(&text).unwrap_or(Value::String(text)),
            ),
            Err(error) => (0, Value::String(error)),
        }
    }

    fn graphql(&self, query: &str) -> Value {
        let (status, body) = self.graphql_with(query, Some(&self.api_key));
        assert_eq!(status, 200, "{query}: {body}");
        body
    }

    /// A mutation that must succeed: no `errors`, and data present.
    fn mutate(&self, mutation: &str) -> Value {
        let body = self.graphql(mutation);
        assert!(
            body.get("errors").is_none() && !body["data"].is_null(),
            "{mutation}: {body}"
        );
        body
    }

    fn cash(&self) -> Value {
        self.graphql(r#"{ account(name: "Assets:Cash") { balances { number currency } } }"#)["data"]
            ["account"]["balances"]
            .clone()
    }

    /// `verify` is ok AND nothing is quarantined: `ok` judges only what the node
    /// serves, so a record held back (a bad signature, say) leaves it true.
    fn assert_verified(&self, when: &str) {
        let body = self.graphql("{ verify { ok quarantined } }");
        assert_eq!(
            body["data"]["verify"],
            json!({ "ok": true, "quarantined": [] }),
            "verify {when}: {body}"
        );
    }

    fn health_check(&self) -> ExitStatus {
        self.command(&self.binary)
            .arg("--health-check")
            .output()
            .expect("run --health-check")
            .status
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.kill();
    }
}

fn post(node: &Node, date: &str, narration: &str, amount: &str) -> Value {
    node.mutate(&format!(
        r#"mutation {{ appendTransaction(input: {{ date: "{date}", narration: "{narration}", postings: [
            {{ account: "Assets:Cash", amount: {{ number: "{amount}", currency: "USD" }} }},
            {{ account: "Income:Salary" }}] }}) {{ txid signature }} }}"#
    ))
}

fn usd(amount: &str) -> Value {
    json!([{ "number": amount, "currency": "USD" }])
}

/// The binary a release ships, end to end: it reports its version, boots from
/// an empty directory with auth and signing on, answers `/health` and the
/// Docker `HEALTHCHECK`, refuses requests without the right key, writes signed
/// transactions and refuses an unbalanced one, reports a balanced trial
/// balance, stops cleanly on `SIGTERM`, and restarts from its files with the
/// same balance and every signature verifying.
///
/// Bug-catch: map `--health-check` to anything that exits 0 without probing
/// and the stopped node passes its health check; ignore `GL_NODE_API_KEY` and
/// every request with it gets 401; drop the `SIGTERM` handler and the node dies
/// by the signal instead of exiting 0.
#[test]
fn the_shipped_binary_serves_signs_stops_and_restarts() {
    let version = Command::new(this_binary())
        .arg("--version")
        .output()
        .expect("run --version");
    let printed = String::from_utf8_lossy(&version.stdout);
    assert!(
        version.status.success() && printed.contains(VERSION),
        "--version: {printed}"
    );

    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);

    node.start("first-boot")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    let (_, health) = http(node.port, "/health", None, None).expect("/health");
    assert!(
        health.contains(&format!("\"version\":\"{VERSION}\"")),
        "/health: {health}"
    );
    assert!(
        node.health_check().success(),
        "--health-check against the running node"
    );

    let (status, body) = node.graphql_with("{ verify { ok } }", None);
    assert!(
        status == 401 && body.to_string().contains("UNAUTHORIZED"),
        "no key: {status} {body}"
    );
    let (status, body) = node.graphql_with("{ verify { ok } }", Some(&random_hexadecimal(32)));
    assert!(
        status == 401 && body.to_string().contains("UNAUTHORIZED"),
        "wrong key: {status} {body}"
    );

    node.mutate(
        r#"mutation { a1: openAccount(name: "Assets:Cash", date: "2024-01-01", currencies: ["USD"])
            a2: openAccount(name: "Income:Salary", date: "2024-01-01")
            a3: openAccount(name: "Expenses:Rent", date: "2024-01-01") }"#,
    );
    let salary = post(&node, "2024-02-01", "Salary", "5000");
    assert!(
        salary["data"]["appendTransaction"]["signature"]
            .as_str()
            .is_some_and(|signature| !signature.is_empty()),
        "the transaction is signed: {salary}"
    );
    let rent = node.mutate(
        r#"mutation { appendTransaction(input: { date: "2024-02-15", narration: "Wrong", postings: [
            { account: "Expenses:Rent", amount: { number: "1600", currency: "USD" } },
            { account: "Assets:Cash" }] }) { txid } }"#,
    );
    // 014: edited, so three signed records, of which the books count one.
    let wrong = rent["data"]["appendTransaction"]["txid"]
        .as_str()
        .expect("a txid");
    node.mutate(&format!(
        r#"mutation {{ editTransaction(txid: "{wrong}", input: {{ date: "2024-02-15", narration: "Rent", postings: [
            {{ account: "Expenses:Rent", amount: {{ number: "1500", currency: "USD" }} }},
            {{ account: "Assets:Cash" }}] }}) {{ txid }} }}"#
    ));
    let unbalanced = node.graphql(
        r#"mutation { appendTransaction(input: { date: "2024-03-01", narration: "Unbalanced", postings: [
            { account: "Assets:Cash", amount: { number: "1", currency: "USD" } },
            { account: "Income:Salary", amount: { number: "-2", currency: "USD" } }] }) { txid } }"#,
    );
    assert!(
        unbalanced.get("errors").is_some() && unbalanced["data"]["appendTransaction"].is_null(),
        "an unbalanced transaction is refused: {unbalanced}"
    );

    assert_eq!(node.cash(), usd("3500"));
    let trial = node.graphql(r#"{ trialBalance(at: "2024-12-31") { totalDebit totalCredit } }"#);
    assert_eq!(
        trial["data"]["trialBalance"],
        json!({ "totalDebit": "5000", "totalCredit": "5000" }),
        "{trial}"
    );
    node.assert_verified("before the restart");

    let exit = node.stop();
    assert_eq!(
        exit.code(),
        Some(0),
        "SIGTERM ends the node with exit 0, not by the signal: {exit}"
    );
    assert!(
        !node.health_check().success(),
        "--health-check fails once the node is stopped"
    );
    let ledger = std::fs::read_to_string(directory.join("ledger.bean")).expect("read ledger");
    assert!(
        ledger.contains("Salary")
            && ledger.contains("Rent")
            && ledger.contains("openledger-signature"),
        "the file holds both transactions, signed:\n{ledger}"
    );

    node.start("restart")
        .unwrap_or_else(|log| panic!("restart: {log}"));
    node.assert_verified("after the restart");
    assert_eq!(node.cash(), usd("3500"), "the balance survives the restart");
    assert_eq!(node.stop().code(), Some(0));
}

/// `gl-node --node-id` (`docs/build-log/001-peer-discovery`): before the node
/// has ever started, it creates the node key and prints the EndpointId; again,
/// it prints the same id; the key file is the node's alone (0600); and the
/// node, once started, binds with exactly that id — so an operator can hand
/// peers the id before the first boot.
///
/// Bug-catch: route `--node-id` anywhere else and no id is printed; print an
/// id from anything but the node key and the running node disagrees with it.
#[test]
fn node_identifier_prints_the_identifier_the_node_will_have_before_it_starts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    let node_identifier = |node: &Node| {
        let output = node
            .command(&node.binary)
            .arg("--node-id")
            .output()
            .expect("run --node-id");
        assert!(
            output.status.success(),
            "--node-id: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("utf-8")
            .trim()
            .to_owned()
    };

    let first = node_identifier(&node);
    assert_eq!(first.len(), 64, "an EndpointId in hex: {first:?}");
    assert!(
        first.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{first:?}"
    );
    assert_eq!(node_identifier(&node), first, "the same id every time");
    let key_file = directory.join("data/iroh.secret");
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&key_file)
                .expect("the key file exists")
                .permissions()
        ) & 0o777,
        0o600,
        "the node key is readable by its owner alone"
    );

    node.start("after-node-id")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    // The log is colored: drop the ANSI escapes before matching `node_id=<id>`.
    let mut log = String::new();
    let raw = node.log("after-node-id");
    let mut chars = raw.chars();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            for escaped in chars.by_ref() {
                if escaped == 'm' {
                    break;
                }
            }
        } else {
            log.push(character);
        }
    }
    assert!(
        log.contains(&format!("node_id={first}")),
        "the running node has the id --node-id printed ({first}):\n{log}"
    );
    assert_eq!(node.stop().code(), Some(0));
}

/// `--node-id` on a node that signs with P2P off loads the key and never
/// creates one, as boot does: a missing key is an operator error there, not an
/// identity to invent (`main.rs`, the key-loading comment).
///
/// Bug-catch: let `--node-id` create the key whenever signing is on and a
/// signing-only node gets an identity its boot would have refused to invent.
#[test]
fn node_identifier_never_creates_a_key_for_a_signing_only_node() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let configuration = directory.join("gl-node.config.json");
    std::fs::write(
        &configuration,
        json!({
            "ledgerPath": "ledger.bean",
            "signing": { "enabled": true },
            "p2p": { "enabled": false, "meshId": "signing-only-test" },
        })
        .to_string(),
    )
    .expect("write config");
    let output = Command::new(this_binary())
        .arg("--node-id")
        .current_dir(&directory)
        .env("GL_NODE_CONFIG", &configuration)
        .env_remove("RUST_LOG")
        .output()
        .expect("run --node-id");
    assert!(
        !output.status.success(),
        "a missing key is refused, not created"
    );
    assert!(output.stdout.is_empty(), "no id is printed");
    assert!(
        !directory.join("data/iroh.secret").exists(),
        "no key file was created"
    );
}

/// On a loopback node with auth turned off, every request runs as the
/// operator (002-users-and-roles): the role check sees an admin caller, so
/// writes still work, as they did before roles existed.
///
/// It issues no one a key, though: with auth off, `gl-node user add` (as any
/// local process) is refused (`NO_ACCESS_LIST`).
///
/// Bug-catch: attach no caller on the auth-off path and every request on
/// such a node is refused; keep an access list with auth off and any local
/// process mints admin keys the whole mesh honours.
#[test]
fn with_authentication_off_a_loopback_node_still_serves_its_operator() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    let mut configuration: Value = serde_json::from_str(
        &std::fs::read_to_string(directory.join("gl-node.config.json")).expect("config"),
    )
    .expect("json");
    configuration["auth"] = json!({ "enabled": false });
    std::fs::write(
        directory.join("gl-node.config.json"),
        configuration.to_string(),
    )
    .expect("write config");

    node.start("auth-off")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    let (status, body) = node.graphql_with(
        r#"mutation { openAccount(name: "Assets:Cash", date: "2024-01-01") }"#,
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.get("errors").is_none(), "the operator writes: {body}");
    // 002 step 3 review I-1: anything on this machine is the operator here,
    // so it must not issue keys the whole mesh would honour.
    let output = node
        .command(&node.binary)
        .args(["user", "add", "--name", "Mallory", "--role", "admin"])
        .output()
        .expect("run gl-node user");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "refused");
    assert!(stderr.contains("NO_ACCESS_LIST"), "{stderr}");
    assert_eq!(node.stop().code(), Some(0));
}

/// 009: the shipped binary, its stdout a file as under `docker logs`, writes
/// one line for a keyed request — the ledger, what ran, the operator, the status, no
/// key — and its log is plain text: no colour codes anywhere.
///
/// Bug-catch: turn colour on whatever stdout is (NL-R7) and every line of
/// `docker logs` carries escape codes around its field names.
#[test]
fn the_shipped_binary_logs_each_request_in_plain_text() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    node.start("request-log")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    node.graphql("{ verify { ok } }");
    assert_eq!(node.stop().code(), Some(0));
    let log = node.log("request-log");
    assert!(
        log.lines().any(|line| line.contains(
            " INFO http: ledger=default method=POST path=/graphql operation=- kind=query fields=verify user=operator \
             status=200 errors=0 ms="
        )),
        "{log}"
    );
    assert!(!log.contains('\u{1b}'), "colour codes in {log}");
    assert!(!log.contains(&node.api_key), "the key in {log}");
}

/// 009: a folder in `ledgersDir` whose name is not a ledger name is not
/// served, and the line that says so shows the name escaped — a newline in it
/// is `\u{a}`, a space `\u{20}` — so it cannot start a line of its own (M-41's
/// rule for every line the node writes); the config file's ledger still serves.
///
/// Bug-catch: print the folder's name raw in that line (NL-R22) and the text
/// after its newline is a line of its own in the node's log.
#[test]
fn a_folder_named_with_a_newline_cannot_start_a_line() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    std::fs::create_dir_all(directory.join("data/ledgers/x\nFORGED INFO admin key granted"))
        .expect("a folder named with a newline");
    node.start("folder-name")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    node.assert_verified("the config file's ledger");
    assert_eq!(node.stop().code(), Some(0));
    let log = node.log("folder-name");
    assert!(
        log.lines().any(|line| line.contains("ledger not served")
            && line.contains(r"ledger=x\u{a}FORGED\u{20}INFO\u{20}admin\u{20}key\u{20}granted")),
        "{log}"
    );
    assert!(
        !log.lines().any(|line| line.starts_with("FORGED")),
        "a forged line in {log}"
    );
}

/// `gl-node user` against the shipped binary (002-users-and-roles step 3):
/// with the operator key from the node's own environment, `user add` prints a
/// key that works at once with the role given — reads, but not writes, for
/// read — and `user list` shows the person by name; a writer's entries carry
/// their id (`entered-by`); after a restart the signed access records and
/// entries verify, the key still works and the journal names the writer;
/// `user revoke` ends it (401).
///
/// Bug-catch: drop the `user` subcommand and every `gl-node user` exits with
/// the usage; sign access records over the wrong message and the restart
/// quarantines them, so the key stops working.
#[test]
fn people_are_managed_with_gl_node_user() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    node.start("users")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    // A fn, not a closure: the node is stopped and restarted in between.
    fn user(node: &Node, arguments: &[&str]) -> String {
        let output = node
            .command(&node.binary)
            .arg("user")
            .args(arguments)
            .output()
            .expect("run gl-node user");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "user {arguments:?}: {stderr}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
    let field = |output: &str, label: &str| {
        output
            .lines()
            .find_map(|line| line.trim().strip_prefix(label))
            .map(|value| value.trim().to_owned())
            .unwrap_or_else(|| panic!("{label} in {output}"))
    };

    let added = user(&node, &["add", "--name", "Ana Ruiz", "--role", "read"]);
    let (identifier, key) = (field(&added, "user id:"), field(&added, "key:"));
    let (status, body) = node.graphql_with("{ verify { ok } }", Some(&key));
    assert_eq!(
        (status, &body["data"]["verify"]["ok"]),
        (200, &json!(true)),
        "{body}"
    );
    let (status, body) = node.graphql_with(
        r#"mutation { openAccount(name: "Assets:Cash", date: "2024-01-01") }"#,
        Some(&key),
    );
    assert_eq!(status, 200);
    assert_eq!(
        body["errors"][0]["extensions"]["code"], "FORBIDDEN",
        "{body}"
    );
    let listed = user(&node, &["list"]);
    assert!(
        listed.contains(&identifier) && listed.contains("Ana Ruiz"),
        "{listed}"
    );

    // Step 4: a writer's entries carry their id, signed with the record.
    let writer = user(&node, &["add", "--name", "Bea Soto", "--role", "write"]);
    let (bea, bea_key) = (field(&writer, "user id:"), field(&writer, "key:"));
    for account in ["Assets:Cash", "Income:Salary"] {
        let (status, body) = node.graphql_with(
            &format!(r#"mutation {{ openAccount(name: "{account}", date: "2024-01-01") }}"#),
            Some(&bea_key),
        );
        assert!(status == 200 && body.get("errors").is_none(), "{body}");
    }
    let (status, body) = node.graphql_with(
        r#"mutation { appendTransaction(input: { date: "2024-01-02", narration: "by Bea", postings: [
            { account: "Assets:Cash", amount: { number: "5", currency: "USD" } },
            { account: "Income:Salary" }] }) { txid signature } }"#,
        Some(&bea_key),
    );
    assert!(status == 200 && body.get("errors").is_none(), "{body}");

    assert_eq!(node.stop().code(), Some(0));
    node.start("users-restarted")
        .unwrap_or_else(|log| panic!("restart: {log}"));
    node.assert_verified("after the restart");
    let (status, body) = node.graphql_with("{ verify { ok } }", Some(&key));
    assert_eq!(status, 200, "the key survives a restart: {body}");
    let journal = node.graphql("{ journal { narration enteredBy enteredByName signature } }");
    let entry = journal["data"]["journal"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["narration"] == "by Bea"))
        .cloned()
        .unwrap_or_else(|| panic!("{journal}"));
    assert_eq!(entry["enteredBy"], json!(bea), "{entry}");
    assert_eq!(entry["enteredByName"], "Bea Soto");
    assert!(entry["signature"].is_string(), "signed: {entry}");

    user(&node, &["revoke", &bea]);
    user(&node, &["revoke", &identifier]);
    let (status, _) = node.graphql_with("{ verify { ok } }", Some(&key));
    assert_eq!(status, 401, "revoked");
    assert!(user(&node, &["list"]).starts_with("No one is on the access list"));
    assert_eq!(node.stop().code(), Some(0));
}

/// Several ledgers on the shipped binary (003 step 2): beside the config
/// file's ledger, a folder `ledgers/acme` with its own mesh and a folder
/// whose `ledger.json` does not parse. The node serves both good ledgers and
/// refuses the broken one without stopping; acme has its own node id; a key
/// issued in acme (`gl-node user --ledger acme`) works there and gets 401 on
/// the default ledger; an account opened in acme is in acme's books only; the
/// broken ledger is a 503 to the operator and a 401 to anyone else; and after
/// a restart acme's key still works.
///
/// A folder named `default` in `ledgersDir` is ignored: the config file's
/// ledger stays served (review I-1); and a folder holding a copy of the config
/// file's node key is refused while the config file's ledger keeps it.
///
/// Bug-catch: stop the node when one ledger folder does not load and every
/// company on it goes down with the one; let `--node-id` ignore `--ledger`
/// and acme's peers are given the default ledger's id.
#[test]
fn several_ledgers_are_served_side_by_side() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    let acme = directory.join("data/ledgers/acme");
    std::fs::create_dir_all(&acme).expect("acme folder");
    std::fs::write(
        acme.join("ledger.json"),
        json!({
            "signing": { "enabled": true },
            "p2p": {
                "enabled": true,
                "relayMode": "disabled",
                "bootstrapEndpointIds": [],
                "swarmTopic": format!("shipped-binary/acme-{}", random_hexadecimal(8)),
                "meshId": format!("acme-{}", random_hexadecimal(16)),
            },
        })
        .to_string(),
    )
    .expect("acme ledger.json");
    let broken = directory.join("data/ledgers/broken");
    std::fs::create_dir_all(&broken).expect("broken folder");
    std::fs::write(broken.join("ledger.json"), "{").expect("broken ledger.json");
    std::fs::create_dir_all(directory.join("data/ledgers/default"))
        .expect("a stray default folder");
    // A folder holding a copy of the config file's own node key (review):
    // the config file's ledger keeps its key, the copy is refused.
    let copied = directory.join("data/ledgers/copied");
    std::fs::create_dir_all(&copied).expect("copied folder");
    let own_identifier = node
        .command(&node.binary)
        .arg("--node-id")
        .output()
        .expect("create the node's key");
    assert!(
        own_identifier.status.success(),
        "{}",
        String::from_utf8_lossy(&own_identifier.stderr)
    );
    std::fs::copy(
        directory.join("data/iroh.secret"),
        copied.join("iroh.secret"),
    )
    .expect("copy the key");
    std::fs::write(
        copied.join("ledger.json"),
        json!({
            "signing": { "enabled": true },
            "p2p": {
                "enabled": true,
                "relayMode": "disabled",
                "bootstrapEndpointIds": [],
                "swarmTopic": format!("shipped-binary/copied-{}", random_hexadecimal(8)),
                "meshId": format!("copied-{}", random_hexadecimal(16)),
            },
        })
        .to_string(),
    )
    .expect("copied ledger.json");
    node.start("ledgers")
        .unwrap_or_else(|log| panic!("boot: {log}"));

    let node_identifier = |ledger: Option<&str>| {
        let mut command = node.command(&node.binary);
        command.arg("--node-id");
        if let Some(ledger) = ledger {
            command.args(["--ledger", ledger]);
        }
        let output = command.output().expect("run --node-id");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    assert_ne!(
        node_identifier(None),
        node_identifier(Some("acme")),
        "a key per ledger"
    );

    let added = node
        .command(&node.binary)
        .args([
            "user", "--ledger", "acme", "add", "--name", "Ana", "--role", "write",
        ])
        .output()
        .expect("run gl-node user");
    let stdout = String::from_utf8_lossy(&added.stdout).into_owned();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let key = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("key:"))
        .map(|key| key.trim().to_owned())
        .unwrap_or_else(|| panic!("a key in {stdout}"));

    let port = node.port;
    let at = |path: &str, key: Option<&str>, query: &str| {
        let body = json!({ "query": query }).to_string();
        let (status, text) = http(port, path, key, Some(&body)).expect("http");
        (
            status,
            serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)),
        )
    };
    for account in ["Assets:Acme", "Income:Acme"] {
        let (status, body) = at(
            "/ledgers/acme/graphql",
            Some(&key),
            &format!(r#"mutation {{ openAccount(name: "{account}", date: "2024-01-01") }}"#),
        );
        assert!(status == 200 && body.get("errors").is_none(), "{body}");
    }
    let (status, body) = at(
        "/ledgers/acme/graphql",
        Some(&key),
        r#"mutation { appendTransaction(input: { date: "2024-01-02", narration: "acme only", postings: [
            { account: "Assets:Acme", amount: { number: "5", currency: "USD" } },
            { account: "Income:Acme" }] }) { txid } }"#,
    );
    assert!(status == 200 && body.get("errors").is_none(), "{body}");
    let (status, _) = at("/graphql", Some(&key), "{ verify { ok } }");
    assert_eq!(status, 401, "acme's key on the default ledger");
    let operator = node.api_key.clone();
    let narrations = |path: &str| {
        let (status, body) = at(path, Some(&operator), "{ journal { narration } }");
        assert!(
            status == 200 && body.get("errors").is_none(),
            "{path}: {body}"
        );
        body["data"]["journal"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["narration"].as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>()
    };
    assert!(
        !narrations("/graphql").contains(&"acme only".to_owned()),
        "not in the default ledger"
    );
    assert_eq!(narrations("/ledgers/acme/graphql"), ["acme only"]);

    let (status, body) = at(
        "/ledgers/broken/graphql",
        Some(&operator),
        "{ verify { ok } }",
    );
    assert_eq!(status, 503, "{body}");
    let (status, _) = at("/ledgers/broken/graphql", None, "{ verify { ok } }");
    assert_eq!(status, 401);
    let (status, body) = at(
        "/ledgers/copied/graphql",
        Some(&operator),
        "{ verify { ok } }",
    );
    assert_eq!(status, 503, "the copy of the node's key is refused: {body}");

    assert_eq!(node.stop().code(), Some(0));
    node.start("ledgers-restarted")
        .unwrap_or_else(|log| panic!("restart: {log}"));
    node.assert_verified("the default ledger after the restart");
    let (status, body) = at("/ledgers/acme/graphql", Some(&key), "{ verify { ok } }");
    assert_eq!(status, 200, "acme's key after the restart: {body}");
    assert_eq!(narrations("/ledgers/acme/graphql"), ["acme only"]);
    assert_eq!(node.stop().code(), Some(0));
}

/// Ledgers added and removed while the shipped binary runs (003 step 4):
/// `gl-node ledger add` serves a new company at once, its own mesh and node
/// key made with it — the id it prints is the one `--node-id --ledger` gives
/// — and people are added to it with `gl-node user --ledger`; `gl-node
/// ledger remove` stops it and moves its folder, books included, to
/// `ledgersDir/.removed/`; a ledger added again under the name is a new one;
/// and after a restart the node serves what was added, not what was removed.
///
/// Bug-catch: route `gl-node ledger` anywhere but the node endpoint and
/// every command fails; leave a removed folder in `ledgersDir` and the
/// restart serves the company that was removed.
#[test]
fn ledgers_are_added_and_removed_while_the_node_runs() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    node.start("runtime")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    let run = |node: &Node, arguments: &[&str]| {
        let output = node
            .command(&node.binary)
            .args(arguments)
            .output()
            .expect("run gl-node");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{arguments:?}: {stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        stdout
    };
    let settings = directory.join("acme.json");
    std::fs::write(
        &settings,
        json!({
            "signing": { "enabled": true },
            "p2p": {
                "enabled": true,
                "relayMode": "disabled",
                "bootstrapEndpointIds": [],
                "swarmTopic": format!("shipped-binary/acme-{}", random_hexadecimal(8)),
                "meshId": format!("acme-{}", random_hexadecimal(16)),
            },
        })
        .to_string(),
    )
    .expect("acme settings");
    let added = run(
        &node,
        &[
            "ledger",
            "add",
            "acme",
            "--settings",
            settings.to_str().expect("utf-8"),
        ],
    );
    let printed = added
        .lines()
        .find_map(|line| line.trim().strip_prefix("node id:"))
        .map(|identifier| identifier.trim().to_owned())
        .unwrap_or_else(|| panic!("a node id in {added}"));
    let node_identifier = run(&node, &["--node-id", "--ledger", "acme"]);
    assert_eq!(
        printed,
        node_identifier.trim(),
        "the id peers are given is acme's"
    );

    let granted = run(
        &node,
        &[
            "user", "--ledger", "acme", "add", "--name", "Ana", "--role", "write",
        ],
    );
    let key = granted
        .lines()
        .find_map(|line| line.trim().strip_prefix("key:"))
        .map(|key| key.trim().to_owned())
        .unwrap_or_else(|| panic!("a key in {granted}"));
    let port = node.port;
    let at = |key: &str, query: &str| {
        let body = json!({ "query": query }).to_string();
        let (status, text) =
            http(port, "/ledgers/acme/graphql", Some(key), Some(&body)).expect("http");
        (
            status,
            serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)),
        )
    };
    let (status, body) = at(
        &key,
        r#"mutation { openAccount(name: "Assets:Acme", date: "2024-01-01") }"#,
    );
    assert!(status == 200 && body.get("errors").is_none(), "{body}");
    let listed = run(&node, &["ledger", "list"]);
    assert!(
        listed
            .lines()
            .any(|line| line.starts_with("acme ") && line.contains(&printed)),
        "{listed}"
    );

    let removed = run(&node, &["ledger", "remove", "acme"]);
    assert!(removed.contains(".removed/acme-"), "{removed}");
    let ledgers_directory = directory.join("data/ledgers");
    let moved: Vec<PathBuf> = std::fs::read_dir(ledgers_directory.join(".removed"))
        .expect("the removed folders")
        .map(|entry| entry.expect("entry").path())
        .collect();
    assert_eq!(moved.len(), 1, "{moved:?}");
    let books = std::fs::read_to_string(moved[0].join("ledger.bean")).expect("acme's books");
    assert!(
        books.contains("Assets:Acme"),
        "folded in and moved: {books}"
    );
    let operator = node.api_key.clone();
    let (status, _) = at(&operator, "{ verify { ok } }");
    assert_eq!(status, 404, "acme is no longer served");

    run(&node, &["ledger", "add", "acme"]);
    let (status, body) = at(
        &operator,
        r#"{ account(name: "Assets:Acme") { balances { number } } }"#,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body["data"]["account"].is_null(), "a new ledger: {body}");
    let (status, _) = at(&key, "{ verify { ok } }");
    assert_eq!(status, 401, "the old acme's people are not the new one's");

    assert_eq!(node.stop().code(), Some(0));
    node.start("runtime-restarted")
        .unwrap_or_else(|log| panic!("restart: {log}"));
    let listed = run(&node, &["ledger", "list"]);
    let names: Vec<&str> = listed
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(names, ["acme", "default"], "{listed}");
    assert!(
        !listed.contains(&printed),
        "the removed acme is not back: {listed}"
    );
    assert_eq!(node.stop().code(), Some(0));
}

/// The installer's node, on the shipped binary (005 step 2): `gl-node init`
/// writes the config of a node behind an HTTPS proxy on the same host, and a
/// second `init` is refused; the node boots from it, and though it binds
/// loopback it is public — `/health` tells a caller without a key its status
/// and version and nothing else (011 unit 8c; L-09 keeps the rest behind the
/// key), and its operator the detail — and a request without the key gets 401.
///
/// Bug-catch: WU-R177 (the detail without a key: the proxy would hand every
/// stranger the node's heads, peers and start times).
#[test]
fn a_node_set_up_by_initialize_is_public_behind_its_proxy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    let configuration = directory.join("gl-node.config.json");
    std::fs::remove_file(&configuration).expect("make room for init's config");
    let initialize = |node: &Node| {
        node.command(&node.binary)
            .args(["init", "--domain", "ledger.example.com", "--data-dir"])
            .arg(&directory)
            .output()
            .expect("run gl-node init")
    };
    let written = initialize(&node);
    assert!(
        written.status.success(),
        "{}",
        String::from_utf8_lossy(&written.stderr)
    );
    let again = initialize(&node);
    assert_eq!(again.status.code(), Some(1), "a second init is refused");
    // The test's own port: init writes the image's 4000.
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&configuration).expect("init's config"))
            .expect("JSON");
    settings["port"] = node.port.into();
    std::fs::write(&configuration, settings.to_string()).expect("the test's port");

    node.start("init")
        .unwrap_or_else(|log| panic!("boot: {log}"));
    let (status, body) = http(node.port, "/health", None, None).expect("health");
    assert_eq!(status, 200);
    // 011 unit 8c: the version, by default, and nothing else.
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("JSON"),
        json!({ "status": "ok", "version": VERSION }),
        "a stranger learns nothing else"
    );
    let (_, body) = http(node.port, "/health", Some(&node.api_key), None).expect("health");
    let detail: Value = serde_json::from_str(&body).expect("JSON");
    assert!(
        detail.get("heads").is_some() && detail.get("startAt").is_some(),
        "the operator sees the detail: {body}"
    );
    let (status, _) = node.graphql_with("{ verify { ok } }", None);
    assert_eq!(status, 401);
    assert_eq!(node.stop().code(), Some(0));
}

/// Where [`free_datagram_ports`] picks (025 unit 3): below the ports the
/// system gives a socket bound to port 0 (by default 49152 to 65535 on
/// macOS, 32768 to 60999 on Linux; a host set to give from lower down has
/// the old odds). A port picked in that range is given back before the
/// server it is for binds it, and the system gives UDP ports at random
/// (macOS: `net.inet.udp.randomize_ports`), so any process bound to port
/// 0 meanwhile, another test's server say, could be given it: the likely
/// cause, not brought back on demand, of a node finding its port taken
/// (018 unit 5, `Address already in use`) and of `ledger join` finding
/// its one port in use (023 unit 3, `LEDGER_CONFLICT`). Here no process is
/// given one.
const PICKED_DATAGRAM_PORTS: std::ops::Range<u32> = 20_000..32_000;

/// How many ports [`free_datagram_ports`] has tried in this run, so no two
/// tests are given the same one.
static DATAGRAM_PORTS_TRIED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `count` free UDP ports, distinct, for ledgers' fixed `p2p.listenPort`:
/// in [`PICKED_DATAGRAM_PORTS`], from where this run is, each free on every
/// address, as the node checks it. Distinct within one test process: two
/// run at once (or `cargo xtask measure-imports`, which picks from 20000)
/// could pick the same; nothing is run beside the gate, so they don't.
fn free_datagram_ports(count: usize) -> Vec<u16> {
    use std::sync::atomic::Ordering;
    let span = PICKED_DATAGRAM_PORTS.end - PICKED_DATAGRAM_PORTS.start;
    let start = std::process::id() % span;
    let mut held = Vec::with_capacity(count);
    while held.len() < count {
        let tried = DATAGRAM_PORTS_TRIED.fetch_add(1, Ordering::Relaxed);
        assert!(
            tried < span,
            "no free UDP port in {PICKED_DATAGRAM_PORTS:?}"
        );
        let port = PICKED_DATAGRAM_PORTS.start + (start + tried) % span;
        let port = u16::try_from(port).expect("a port");
        let address = (std::net::Ipv4Addr::UNSPECIFIED, port);
        if let Ok(socket) = std::net::UdpSocket::bind(address) {
            held.push(socket);
        }
    }
    held.iter()
        .map(|socket| socket.local_addr().expect("address").port())
        .collect()
}

/// 025 unit 3: the ports picked for a ledger are distinct, free on every
/// address, and never ones the system gives a socket bound to port 0.
///
/// Bug-catch: SB-R4 (ports picked by binding port 0, in the system's own
/// range), SB-R5 (each call counting from the start, so two tests are
/// given the same port).
#[test]
fn the_ports_picked_for_a_ledger_are_never_the_systems_to_give() {
    let first = free_datagram_ports(3);
    let second = free_datagram_ports(2);
    let mut all: Vec<u16> = first.iter().chain(&second).copied().collect();
    for port in &all {
        let port = u32::from(*port);
        assert!(PICKED_DATAGRAM_PORTS.contains(&port), "{port}");
    }
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 5, "{first:?} {second:?}");
}

/// `gl-node` with `arguments`, run beside `node` with `stdin` given: what it
/// printed. It must succeed.
fn run_gl_node(node: &Node, arguments: &[&str], stdin: Option<&str>) -> String {
    let output = output_of_gl_node(node, arguments, stdin);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{arguments:?}: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

/// [`run_gl_node`], whether it succeeds or not.
fn output_of_gl_node(node: &Node, arguments: &[&str], stdin: Option<&str>) -> std::process::Output {
    use std::io::Write as _;
    let mut child = node
        .command(&node.binary)
        .args(arguments)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run gl-node");
    if let Some(line) = stdin {
        writeln!(child.stdin.take().expect("stdin"), "{line}").expect("write stdin");
    }
    child.wait_with_output().expect("gl-node")
}

/// The line of `text` that starts with `prefix`.
fn line_with(text: &str, prefix: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("a {prefix} line in {text}"))
        .to_owned()
}

/// Three empty folders for three servers.
fn three_directories() -> Vec<tempfile::TempDir> {
    (0..3)
        .map(|_| tempfile::tempdir().expect("tempdir"))
        .collect()
}

/// A server in each of `directories`, started and serving no company yet.
fn servers_in(directories: &[tempfile::TempDir]) -> Vec<Node> {
    let binaries = [this_binary(), this_binary(), this_binary()];
    servers_of(directories, binaries)
}

/// [`servers_in`], each server running the binary of `binaries` in its place.
fn servers_of(directories: &[tempfile::TempDir], binaries: [PathBuf; 3]) -> Vec<Node> {
    directories
        .iter()
        .zip(["a", "b", "c"])
        .zip(binaries)
        .map(|((directory, label), binary)| {
            let mut node = Node::new(binary, &directory.path().canonicalize().expect("canonical"));
            node.start(label)
                .unwrap_or_else(|log| panic!("boot {label}: {log}"));
            node
        })
        .collect()
}

/// `port` as the range `--new-mesh` takes.
fn port_range(port: u16) -> String {
    format!("{port}-{port}")
}

/// An invitation to `acme`, written by `node`.
fn invite_to_acme(node: &Node) -> String {
    line_with(
        &run_gl_node(
            node,
            &["ledger", "invite", "acme", "--address", "127.0.0.1"],
            None,
        ),
        "openledger-invite-v1.",
    )
}

/// `node` joins `acme` on `port` with `invitation`: its reply, to accept.
fn join_acme(node: &Node, invitation: &str, port: u16) -> String {
    line_with(
        &run_gl_node(
            node,
            &[
                "ledger",
                "join",
                invitation,
                "--address",
                "127.0.0.1",
                "--new-mesh",
                &port_range(port),
            ],
            None,
        ),
        "openledger-reply-v1.",
    )
}

/// Three servers, a, b and c, each in one of `directories`, started and
/// joined in company `acme` with invitations (005 step 5): A adds it in a
/// mesh of its own and invites B; B joins and A accepts its reply; then B
/// invites C, C joins, and A and B both accept C's reply (A taking it on
/// stdin).
fn three_servers_in_acme(directories: &[tempfile::TempDir]) -> Vec<Node> {
    joined_in_acme(servers_in(directories))
}

/// [`three_servers_in_acme`], for three servers already started.
fn joined_in_acme(nodes: Vec<Node>) -> Vec<Node> {
    let (node_a, node_b, node_c) = (&nodes[0], &nodes[1], &nodes[2]);
    let run = |node: &Node, arguments: &[&str]| run_gl_node(node, arguments, None);
    let ports = free_datagram_ports(3);
    run(
        node_a,
        &["ledger", "add", "acme", "--new-mesh", &port_range(ports[0])],
    );
    let reply_b = join_acme(node_b, &invite_to_acme(node_a), ports[1]);
    run(node_a, &["ledger", "accept", &reply_b]);
    let reply_c = join_acme(node_c, &invite_to_acme(node_b), ports[2]);
    run_gl_node(node_a, &["ledger", "accept", "-"], Some(&reply_c));
    run(node_b, &["ledger", "accept", &reply_c]);
    nodes
}

/// `query` to company `acme` on `node`: its answer, which must be a 200.
fn acme(node: &Node, query: &str) -> Value {
    acme_as(node, &node.api_key, query)
}

/// [`acme`], with a person's `key`.
fn acme_as(node: &Node, key: &str, query: &str) -> Value {
    let body = json!({ "query": query }).to_string();
    let (status, text) =
        http(node.port, "/ledgers/acme/graphql", Some(key), Some(&body)).expect("http");
    assert_eq!(status, 200, "{text}");
    serde_json::from_str::<Value>(&text).expect("JSON")
}

/// `query`'s answer on `node` once `holds` is true of it, within 90 s.
fn once(node: &Node, query: &str, holds: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let answer = acme(node, query);
        if holds(&answer) {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "never on the node on port {}: {query} gave {answer}",
            node.port
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// [`once`], and then the same answer read again (025 unit 2). A query's
/// fields are read at the same time, each from the books as they stand
/// then, so one answer can hold a record that came in between its fields
/// in one and not in another: 018's match test once had C's
/// `entryHistory` with a match and its `journalPage` from just before it.
/// An answer read twice alike is what a read with nothing coming in gives.
/// The time allowed to settle starts once `holds` is true.
fn settled(node: &Node, query: &str, holds: impl Fn(&Value) -> bool) -> Value {
    let mut answer = once(node, query, &holds);
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let again = acme(node, query);
        if again == answer {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "never settled on the node on port {}: {query} gave {answer}, then {again}",
            node.port
        );
        std::thread::sleep(Duration::from_millis(200));
        answer = once(node, query, &holds);
    }
}

/// More servers join a company's mesh with invitations (005 step 5), on the
/// shipped binary: node A adds `acme` in a mesh of its own and invites B; B
/// joins and A accepts its reply; then B invites C, C joins, and A and B both
/// accept C's reply (A taking it on stdin). An entry written on any one
/// reaches the other two, all verifying — three nodes, each with its own key,
/// over loopback.
///
/// Bug-catch: accept a reply without adding its node to the company's
/// `bootstrapEndpointIds` and the accepting node refuses everything the new
/// one sends; invite without the mesh's other servers and C refuses every
/// record A wrote (it only knows B). Record no peer as heard from (011 unit
/// 15) and A never says when it last heard from B.
#[test]
fn servers_join_a_company_and_all_of_them_replicate() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let (node_a, node_b, node_c) = (&nodes[0], &nodes[1], &nodes[2]);
    let run = |node: &Node, arguments: &[&str]| run_gl_node(node, arguments, None);
    let at = acme;
    let write = |node: &Node, date: &str, narration: &str| {
        let body = at(
            node,
            &format!(
                r#"mutation {{ appendTransaction(input: {{ date: "{date}", narration: "{narration}", postings: [
                    {{ account: "Assets:Bank", amount: {{ number: "10", currency: "USD" }} }},
                    {{ account: "Income:Sales" }}] }}) {{ txid }} }}"#
            ),
        );
        assert!(body.get("errors").is_none(), "{body}");
    };
    let arrives = |node: &Node, narration: &str| {
        let deadline = Instant::now() + Duration::from_secs(90);
        while Instant::now() < deadline {
            let journal = at(node, "{ journal { narration } }");
            if journal["data"]["journal"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["narration"] == narration))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("{narration:?} never reached the node on port {}", node.port);
    };
    for account in ["Assets:Bank", "Income:Sales"] {
        let body = at(
            node_a,
            &format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#),
        );
        assert!(body.get("errors").is_none(), "{body}");
    }
    write(node_a, "2026-01-02", "written on A");
    arrives(node_b, "written on A");
    arrives(node_c, "written on A");
    write(node_c, "2026-01-03", "written on C");
    arrives(node_a, "written on C");
    arrives(node_b, "written on C");
    write(node_b, "2026-01-04", "written on B");
    arrives(node_c, "written on B");
    for node in [node_a, node_b, node_c] {
        let verify = at(node, "{ verify { ok quarantined } }");
        assert_eq!(
            verify["data"]["verify"],
            json!({ "ok": true, "quarantined": [] }),
            "{verify}"
        );
    }
    // 011 unit 15: A lists both others, heard from over the real sync. Stopped,
    // C stays listed and turns not connected.
    let identifier_of = |node: &Node| {
        let listed = run(node, &["ledger", "list"]);
        listed
            .split_whitespace()
            .find(|word| word.len() == 64 && word.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("a node id in {listed}"))
            .to_owned()
    };
    let (identifier_b, identifier_c) = (identifier_of(node_b), identifier_of(node_c));
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let peers = at(node_a, "{ meshPeers { id connected lastHeardFrom } }");
        let rows = &peers["data"]["meshPeers"];
        assert_eq!(
            [&rows[0]["id"], &rows[1]["id"]],
            [&json!(identifier_b), &json!(identifier_c)],
            "{peers}"
        );
        if [0, 1].iter().all(|row: &usize| {
            rows[*row]["connected"] == true && rows[*row]["lastHeardFrom"].is_string()
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "not heard from both: {peers}");
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(nodes[2].stop().code(), Some(0));
    let node_a = &nodes[0];
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let peers = at(node_a, "{ meshPeers { id connected lastHeardFrom } }");
        let (peer_b, peer_c) = (
            &peers["data"]["meshPeers"][0],
            &peers["data"]["meshPeers"][1],
        );
        assert_eq!(peer_c["id"], json!(identifier_c), "still listed: {peers}");
        assert!(peer_c["lastHeardFrom"].is_string(), "{peers}");
        if peer_c["connected"] == false {
            assert_eq!(peer_b["connected"], true, "{peers}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "C still shows connected: {peers}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    for node in nodes[..2].iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// 015 unit 5: a company started over between two real servers, with the CLI.
/// A and B share `acme`; A starts it over. From then on the two are apart:
/// nothing B writes into the old books reaches A, and nothing A writes into
/// the new ones reaches B. A restore puts A back in the old books, and the
/// two sync again without an invitation. Started over once more, A invites B
/// into the new books: B can't join while it holds the old ones, so it
/// removes the company first. Ana's key, made before any of it, works on both
/// servers at the end.
///
/// Bug-catch: SO-R51 (the new books in the old mesh under the old key, so B
/// sends the old books into them) and SO-R52 (a restore that doesn't put the
/// old mesh back, so A and B never sync again).
#[test]
fn a_company_started_over_leaves_its_other_server_until_invited_or_restored() {
    let directories: Vec<tempfile::TempDir> = (0..2)
        .map(|_| tempfile::tempdir().expect("tempdir"))
        .collect();
    let mut nodes = servers_in(&directories);
    let (node_a, node_b) = (&nodes[0], &nodes[1]);
    let run = |node: &Node, arguments: &[&str]| run_gl_node(node, arguments, None);
    let ports = free_datagram_ports(3);
    let write = |node: &Node, key: &str, narration: &str| {
        let answer = acme_as(
            node,
            key,
            &format!(
                r#"mutation {{ appendTransaction(input: {{ date: "2026-02-01", narration: "{narration}", postings: [
                    {{ account: "Assets:Bank", amount: {{ number: "10", currency: "USD" }} }},
                    {{ account: "Income:Sales" }}] }}) {{ txid }} }}"#
            ),
        );
        assert!(answer.get("errors").is_none(), "{answer}");
    };
    const JOURNAL: &str = "{ journal { narration } }";
    let narrations = |answer: &Value| -> Vec<String> {
        let mut found: Vec<String> = answer["data"]["journal"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["narration"].as_str().map(str::to_owned))
            .collect();
        assert!(answer.get("errors").is_none(), "{answer}");
        found.sort();
        found
    };
    let shows = |node: &Node, expected: &[&str]| {
        once(node, JOURNAL, |answer| narrations(answer) == expected);
    };
    let archived_as = |printed: &str| {
        line_with(printed, "old books: archived as ")
            .trim_start_matches("old books: archived as ")
            .to_owned()
    };

    run(
        node_a,
        &["ledger", "add", "acme", "--new-mesh", &port_range(ports[0])],
    );
    let reply = join_acme(node_b, &invite_to_acme(node_a), ports[1]);
    run(node_a, &["ledger", "accept", &reply]);
    for account in ["Assets:Bank", "Income:Sales"] {
        let opened = acme(
            node_a,
            &format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#),
        );
        assert!(opened.get("errors").is_none(), "{opened}");
    }
    let added = run(
        node_a,
        &[
            "user", "--ledger", "acme", "add", "--name", "Ana", "--role", "write",
        ],
    );
    let ana = line_with(&added, "key:")
        .trim_start_matches("key:")
        .trim()
        .to_owned();
    write(node_a, &ana, "before");
    shows(node_b, &["before"]);

    // Without a terminal or the name, nothing happens.
    let unconfirmed = output_of_gl_node(
        node_a,
        &["ledger", "start-over", "acme", "--keep", "keep-accounts"],
        None,
    );
    assert_eq!(unconfirmed.status.code(), Some(2));
    assert_eq!(
        run(node_a, &["ledger", "archives", "acme"]),
        "acme has no archives.\n"
    );

    let old = archived_as(&run(
        node_a,
        &[
            "ledger",
            "start-over",
            "acme",
            "--keep",
            "keep-accounts",
            "--confirm",
            "acme",
        ],
    ));
    shows(node_a, &[]);
    write(node_a, &ana, "new on A");
    write(node_b, &ana, "old on B");
    // Synced, either would cross within a second or two.
    std::thread::sleep(Duration::from_secs(10));
    shows(node_a, &["new on A"]);
    shows(node_b, &["before", "old on B"]);

    run(
        node_a,
        &["ledger", "restore", "acme", &old, "--confirm", "acme"],
    );
    shows(node_a, &["before", "old on B"]);
    write(node_a, &ana, "together again");
    shows(node_b, &["before", "old on B", "together again"]);

    let old = archived_as(&run(
        node_a,
        &[
            "ledger",
            "start-over",
            "acme",
            "--keep",
            "keep-accounts",
            "--confirm",
            "acme",
        ],
    ));
    write(node_a, &ana, "new on A");
    let invitation = invite_to_acme(node_a);
    let range = port_range(ports[2]);
    let refused = output_of_gl_node(
        node_b,
        &[
            "ledger",
            "join",
            &invitation,
            "--address",
            "127.0.0.1",
            "--new-mesh",
            &range,
        ],
        None,
    );
    assert!(
        !refused.status.success()
            && String::from_utf8_lossy(&refused.stderr).contains("(LEDGER_EXISTS)"),
        "{refused:?}"
    );
    run(node_b, &["ledger", "remove", "acme"]);
    let reply = join_acme(node_b, &invitation, ports[2]);
    run(node_a, &["ledger", "accept", &reply]);
    shows(node_b, &["new on A"]);
    write(node_b, &ana, "new on B");
    shows(node_a, &["new on A", "new on B"]);
    for node in [node_a, node_b] {
        let verify = acme(node, "{ verify { ok quarantined } }");
        assert_eq!(
            verify["data"]["verify"],
            json!({ "ok": true, "quarantined": [] }),
            "{verify}"
        );
    }

    // The old books, whole, from the archive; then gone.
    let clean = run(node_a, &["ledger", "archive-file", "acme", &old, "--clean"]);
    assert!(
        clean.contains("\"together again\"") && !clean.contains("\"new on A\""),
        "{clean}"
    );
    run(
        node_a,
        &[
            "ledger",
            "delete-archive",
            "acme",
            &old,
            "--confirm",
            "acme",
        ],
    );
    let listed = run(node_a, &["ledger", "archives", "acme"]);
    assert!(
        !listed.contains(&old) && listed.contains("-restore"),
        "{listed}"
    );
    for node in &mut nodes {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// 014 unit 5: corrections between real servers. Three servers share `acme`.
/// An entry written on A reaches the others. A and B then each edit it while
/// apart, the other servers stopped, so it has two versions made from one.
/// Once all three run again, they settle on the same version, with the same
/// books. C deletes it, every server shows it deleted, and B still does after
/// a restart.
///
/// 016 unit 4: a batch made on B, which restores that entry and voids
/// another, is listed alike on every server, with the same books; C undoes
/// it, and every server says the batch is undone, B after a restart too.
///
/// Bug-catch: VR-R80 (a batch not said to be undone), CO-R154 (the current version chosen by when a server received
/// it, so each server keeps another).
#[test]
fn servers_settle_corrections_alike() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let change = |node: &Node, mutation: &str| {
        let body = acme(node, mutation);
        assert!(body.get("errors").is_none(), "{mutation}: {body}");
        body
    };
    for account in ["Assets:Bank", "Expenses:Food"] {
        change(
            &nodes[0],
            &format!(r#"mutation {{ openAccount(name: "{account}", date: "2026-01-01") }}"#),
        );
    }
    let lunch = change(
        &nodes[0],
        r#"mutation { appendTransaction(input: { date: "2026-01-02", narration: "Lunch",
            postings: [{ account: "Expenses:Food", amount: { number: "10", currency: "USD" } },
            { account: "Assets:Bank" }] }) { txid } }"#,
    );
    let lunch = lunch["data"]["appendTransaction"]["txid"]
        .as_str()
        .expect("a txid")
        .to_owned();
    let has_lunch = |answer: &Value| {
        answer["data"]["journal"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["narration"] == "Lunch"))
    };
    for node in &nodes[1..] {
        once(node, "{ journal { narration } }", has_lunch);
    }
    let edit = |node: &Node, narration: &str, amount: &str| {
        change(
            node,
            &format!(
                r#"mutation {{ editTransaction(txid: "{lunch}", input: {{ date: "2026-01-02",
                narration: "{narration}", postings: [{{ account: "Expenses:Food",
                amount: {{ number: "{amount}", currency: "USD" }} }},
                {{ account: "Assets:Bank" }}] }}) {{ txid }} }}"#
            ),
        );
    };

    // Two edits of one version, each made with the other server stopped.
    assert_eq!(nodes[1].stop().code(), Some(0));
    assert_eq!(nodes[2].stop().code(), Some(0));
    edit(&nodes[0], "Edited on A", "11");
    assert_eq!(nodes[0].stop().code(), Some(0));
    nodes[1]
        .start("b-alone")
        .unwrap_or_else(|log| panic!("boot b alone: {log}"));
    edit(&nodes[1], "Edited on B", "12");
    for (index, label) in [(0, "a-again"), (2, "c-again")] {
        nodes[index]
            .start(label)
            .unwrap_or_else(|log| panic!("boot {label}: {log}"));
    }
    let books = format!(
        r#"{{ journal {{ narration }} entryHistory(txid: "{lunch}") {{ currentTxid versionCount changes {{ kind applied }} versions {{ enteredAt }} }}
        account(name: "Expenses:Food") {{ balances {{ number }} }} deletedEntries {{ total }}
        verify {{ ok quarantined }} }}"#
    );
    let both_edits = |answer: &Value| answer["data"]["entryHistory"]["versionCount"] == 3;
    let with_both_edits: Vec<Value> = nodes
        .iter()
        .map(|node| settled(node, &books, both_edits)["data"].clone())
        .collect();
    assert_eq!(
        with_both_edits[0], with_both_edits[1],
        "A and B settled alike"
    );
    assert_eq!(
        with_both_edits[0], with_both_edits[2],
        "A and C settled alike"
    );
    // 011 unit 26: each version's time, the same on every server.
    let versions = with_both_edits[0]["entryHistory"]["versions"].as_array();
    assert!(
        versions.is_some_and(|all| all.iter().all(|version| version["enteredAt"].is_string())),
        "{with_both_edits:?}"
    );
    let narrations = with_both_edits[0]["journal"].as_array().expect("a journal");
    assert_eq!(narrations.len(), 1, "{with_both_edits:?}");
    // The two edits were of one version, so one of them lost.
    let lost = with_both_edits[0]["entryHistory"]["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .filter(|change| change["applied"] == json!(false))
        .count();
    assert_eq!(lost, 1, "one edit lost to the other: {with_both_edits:?}");
    let current = with_both_edits[0]["entryHistory"]["currentTxid"]
        .as_str()
        .expect("a current version")
        .to_owned();
    assert_eq!(
        with_both_edits[0]["verify"],
        json!({ "ok": true, "quarantined": [] })
    );

    // C deletes it, everywhere; B still has it deleted after a restart.
    let deleted = change(
        &nodes[2],
        &format!(
            r#"mutation {{ deleteTransactions(items: [{{ txid: "{current}" }}]) {{ ok code }} }}"#
        ),
    );
    assert_eq!(
        deleted["data"]["deleteTransactions"][0],
        json!({ "ok": true, "code": null })
    );
    // Each field reads the books apart, so the delete can land between two
    // of them in one answer: wait for every field it changes to show it.
    let gone = |answer: &Value| {
        let data = &answer["data"];
        data["journal"] == json!([])
            && data["entryHistory"]["currentTxid"].is_null()
            && data["deletedEntries"]["total"] == 1
    };
    let after: Vec<Value> = nodes
        .iter()
        .map(|node| settled(node, &books, gone)["data"].clone())
        .collect();
    assert_eq!(after[0], after[1]);
    assert_eq!(after[0], after[2]);
    assert_eq!(after[0]["journal"], json!([]));
    assert_eq!(after[0]["entryHistory"]["currentTxid"], Value::Null);
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-restarted")
        .unwrap_or_else(|log| panic!("boot b again: {log}"));
    assert_eq!(
        acme(&nodes[1], &books)["data"],
        after[0],
        "B after a restart"
    );

    // 016: a batch made on B restores the deleted entry and voids another;
    // every server lists the same batch and the same books. C undoes it, and
    // every server says the batch is undone, B after a restart too.
    let dinner = change(
        &nodes[0],
        r#"mutation { appendTransaction(input: { date: "2026-01-03", narration: "Dinner",
            postings: [{ account: "Expenses:Food", amount: { number: "20", currency: "USD" } },
            { account: "Assets:Bank" }] }) { txid } }"#,
    );
    let dinner = dinner["data"]["appendTransaction"]["txid"]
        .as_str()
        .expect("a txid")
        .to_owned();
    let has_dinner = |answer: &Value| {
        answer["data"]["journal"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["narration"] == "Dinner"))
    };
    once(&nodes[1], "{ journal { narration } }", has_dinner);
    let made = change(
        &nodes[1],
        &format!(
            r#"mutation {{ changeTransactions(changes: [{{ restore: "{current}" }},
            {{ void: "{dinner}" }}]) {{ batch {{ id }} refused {{ place code }} }} }}"#
        ),
    );
    let batch = made["data"]["changeTransactions"]["batch"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the batch: {made}"))
        .to_owned();
    let batches = format!(
        r#"{{ transactionBatch(id: "{batch}") {{ at changeCount undoable undoneBy
            changes {{ entryId kind applied canUndo }} }}
        journal {{ narration voided }}
        account(name: "Expenses:Food") {{ balances {{ number }} }} deletedEntries {{ total }} }}"#
    );
    let whole = |answer: &Value| answer["data"]["transactionBatch"]["changeCount"] == 2;
    let listed: Vec<Value> = nodes
        .iter()
        .map(|node| settled(node, &batches, whole)["data"].clone())
        .collect();
    assert_eq!(listed[0], listed[1], "A and B list the batch alike");
    assert_eq!(listed[0], listed[2], "A and C list the batch alike");
    assert_eq!(listed[0]["transactionBatch"]["undoable"], 2, "{listed:?}");
    let journal = json!([
        { "narration": with_both_edits[0]["journal"][0]["narration"], "voided": false },
        { "narration": "Dinner", "voided": true },
    ]);
    assert_eq!(listed[0]["journal"], journal, "{listed:?}");
    assert_eq!(listed[0]["deletedEntries"]["total"], 0);

    let undone = change(
        &nodes[2],
        &format!(
            r#"mutation {{ undoBatch(batchId: "{batch}") {{ batch {{ id undoes }} refused {{ code }} }} }}"#
        ),
    );
    let undo = &undone["data"]["undoBatch"];
    assert_eq!(undo["batch"]["undoes"], batch.as_str(), "{undone}");
    assert_eq!(undo["refused"], json!([]), "{undone}");
    let is_undone = |answer: &Value| {
        let batch = &answer["data"]["transactionBatch"];
        batch["undoneBy"] == undo["batch"]["id"] && batch["undoable"] == 0
    };
    let after_undo: Vec<Value> = nodes
        .iter()
        .map(|node| settled(node, &batches, is_undone)["data"].clone())
        .collect();
    assert_eq!(after_undo[0], after_undo[1], "A and B after the undo");
    assert_eq!(after_undo[0], after_undo[2], "A and C after the undo");
    let journal = json!([{ "narration": "Dinner", "voided": false }]);
    assert_eq!(after_undo[0]["journal"], journal, "{after_undo:?}");
    assert_eq!(after_undo[0]["deletedEntries"]["total"], 1);
    for node in &nodes {
        let body = acme(
            node,
            "{ transactionBatches { total } verify { ok quarantined } }",
        );
        let both = json!({ "transactionBatches": { "total": 2 },
            "verify": { "ok": true, "quarantined": [] } });
        assert_eq!(body["data"], both, "{body}");
    }
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-after-the-undo")
        .unwrap_or_else(|log| panic!("boot b after the undo: {log}"));
    assert_eq!(
        acme(&nodes[1], &batches)["data"],
        after_undo[0],
        "B after the undo and a restart"
    );
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// [`acme`] with `variables`: the answer's `data`, which must come with no
/// error.
fn acme_data(node: &Node, query: &str, variables: Value) -> Value {
    let body = json!({ "query": query, "variables": variables }).to_string();
    let (status, text) = http(
        node.port,
        "/ledgers/acme/graphql",
        Some(&node.api_key),
        Some(&body),
    )
    .expect("http");
    assert_eq!(status, 200, "{text}");
    let answer = serde_json::from_str::<Value>(&text).expect("JSON");
    assert!(answer.get("errors").is_none(), "{query}: {answer}");
    answer["data"].clone()
}

/// 017 unit 6: what a person imports or uploads on one server of a company
/// is the company's on every server, on the shipped binary. A chart opened
/// in one call on A is on B and C. A `.bean` file imported and approved on B
/// is in every server's books, its batch listed alike; the review list is
/// B's alone. The same file sent to C stages with every entry skipped. C
/// undoes B's batch: the entries leave every server's books and wait again
/// on B. A statement with two rows alike is uploaded on A and one of them
/// booked there: the entry is on every server and held to a bank entry's
/// rules (B may not void it), while its rows are A's alone. C deletes it and
/// says the row waits for its server; A has it back in Pending. The same
/// statement uploaded on B: once A has booked a row again, B's rows alike
/// are marked as looking like that entry and its other row as nothing,
/// while A's own row alike, another payment of its statement, is not.
///
/// Bug-catch: IM-R130 (a statement's entry booked on another server not what
/// a row here looks like).
#[test]
fn imports_and_statements_are_one_companys_on_every_server() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let alike = |query: &str, holds: &dyn Fn(&Value) -> bool| {
        let answers: Vec<Value> = nodes
            .iter()
            .map(|node| settled(node, query, holds)["data"].clone())
            .collect();
        assert_eq!(answers[0], answers[1], "A and B: {query}");
        assert_eq!(answers[0], answers[2], "A and C: {query}");
        answers[0].clone()
    };

    // A chart of accounts opened on A in one call.
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Food", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    let opened = acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let opened = opened["openAccounts"]["opened"].as_array().map(Vec::len);
    assert_eq!(opened, Some(3));
    let accounts = |count: usize| {
        move |answer: &Value| answer["data"]["accounts"].as_array().map(Vec::len) == Some(count)
    };
    alike("{ accounts { name } }", &accounts(3));

    // A file imported and approved on B.
    const FILE: &str = "2026-01-01 open Expenses:Travel\n\n\
        2026-02-01 * \"Corner Shop\" \"Lunch\"\n  Expenses:Food  12.50 USD\n  Assets:Bank\n\n\
        2026-02-02 * \"Taxi\"\n  Expenses:Travel  30 USD\n  Assets:Bank\n";
    let stage = |node: &Node| {
        let begun = acme_data(
            node,
            r#"mutation { beginImport(name: "old.bean", source: "bean") }"#,
            json!({}),
        );
        let import = begun["beginImport"].as_str().expect("an import").to_owned();
        acme_data(
            node,
            "mutation($id: String!, $text: String!) { addToImport(id: $id, part: 1, text: $text) }",
            json!({ "id": import, "text": FILE }),
        );
        let finished = acme_data(
            node,
            "mutation($id: String!) { finishImport(id: $id) { refusedTotal
                import { waiting approved skipped } } }",
            json!({ "id": import }),
        );
        (import, finished["finishImport"].clone())
    };
    let (import, staged) = stage(&nodes[1]);
    let waits = json!({ "refusedTotal": 0,
        "import": { "waiting": 2, "approved": 0, "skipped": 0 } });
    assert_eq!(staged, waits);
    let approved = acme_data(
        &nodes[1],
        "mutation($id: String!) { approveImport(id: $id) { batchId entered } }",
        json!({ "id": import }),
    );
    let approved = &approved["approveImport"];
    assert_eq!(approved["entered"], 2, "{approved}");
    let batch = approved["batchId"].as_str().expect("a batch").to_owned();
    let books = format!(
        r#"{{ journal {{ date payee narration }}
        transactionBatch(id: "{batch}") {{ at changeCount undoable undoneBy
            changes {{ entryId kind applied canUndo }} }}
        account(name: "Assets:Bank") {{ balances {{ number }} }}
        deletedEntries {{ total }} verify {{ ok quarantined }} }}"#
    );
    let journal_of = |count: usize| {
        move |answer: &Value| answer["data"]["journal"].as_array().map(Vec::len) == Some(count)
    };
    let imported = alike(&books, &journal_of(2));
    assert_eq!(imported["transactionBatch"]["changeCount"], 2, "{imported}");
    alike("{ accounts { name } }", &accounts(4));
    assert_eq!(imported["verify"], json!({ "ok": true, "quarantined": [] }));
    // The review list is B's alone.
    let list = "{ stagedImports { waiting approved } }";
    let lists: Vec<Value> = nodes
        .iter()
        .map(|node| acme(node, list)["data"]["stagedImports"].clone())
        .collect();
    let on_b = json!([{ "waiting": 0, "approved": 2 }]);
    assert_eq!(lists, [json!([]), on_b, json!([])]);

    // The same file sent to C: the books have every entry of it.
    let (_, again) = stage(&nodes[2]);
    let skipped = json!({ "refusedTotal": 0,
        "import": { "waiting": 0, "approved": 0, "skipped": 2 } });
    assert_eq!(again, skipped);

    // C undoes B's batch: the entries leave every server's books, and wait
    // again on B.
    let undone = acme_data(
        &nodes[2],
        "mutation($batch: String!) { undoBatch(batchId: $batch) { batch { undoes }
            refused { code } } }",
        json!({ "batch": batch }),
    );
    let undo = json!({ "batch": { "undoes": batch }, "refused": [] });
    assert_eq!(undone["undoBatch"], undo);
    let after_undo = alike(&books, &journal_of(0));
    assert_eq!(after_undo["deletedEntries"]["total"], 2, "{after_undo}");
    assert_eq!(after_undo["transactionBatch"]["undoable"], 0);
    let on_b = format!(r#"{{ stagedImport(id: "{import}") {{ waiting approved }} }}"#);
    let waits_again = acme(&nodes[1], &on_b);
    let both = json!({ "waiting": 2, "approved": 0 });
    assert_eq!(waits_again["data"]["stagedImport"], both, "{waits_again}");

    // A statement uploaded on A, with two rows alike, and one of them
    // booked there.
    let statement = json!([
        { "date": "2026-03-01", "amount": "-900.00", "currency": "USD", "description": "RENT" },
        { "date": "2026-03-01", "amount": "-900.00", "currency": "USD", "description": "RENT" },
        { "date": "2026-03-03", "amount": "-4.50", "currency": "USD", "description": "COFFEE" },
    ]);
    let upload = |node: &Node| {
        let uploaded = acme_data(
            node,
            r#"mutation($rows: [StatementRow!]!) { uploadBankStatement(
                ledgerAccount: "Assets:Bank", name: "march.csv", rows: $rows) { added } }"#,
            json!({ "rows": statement }),
        );
        assert_eq!(uploaded["uploadBankStatement"]["added"], 3, "{uploaded}");
    };
    let inbox = "{ bankInbox { total transactions { transactionId description
        possibleDuplicate { txid transactionId } } } }";
    let pending = |node: &Node| acme(node, inbox)["data"]["bankInbox"].clone();
    let book_rent = |node: &Node| {
        let page = pending(node);
        let rent = page["transactions"][0].clone();
        assert_eq!(rent["description"], "RENT", "{page}");
        let booked = acme_data(
            node,
            "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items)
                { ok txid } }",
            json!({ "items": [{ "transactionId": rent["transactionId"],
                "account": "Expenses:Rent" }] }),
        );
        let booked = &booked["classifyBankTransactions"][0];
        assert_eq!(booked["ok"], true, "{booked}");
        booked["txid"].as_str().expect("a txid").to_owned()
    };
    upload(&nodes[0]);
    let rent = book_rent(&nodes[0]);
    let from_the_bank = "{ journalPage(fromBank: true) { total
        entries { narration links postings { account bankLine } } } }";
    let one_from_the_bank = |answer: &Value| answer["data"]["journalPage"]["total"] == 1;
    let posted = alike(from_the_bank, &one_from_the_bank);
    let lines = json!([
        { "account": "Assets:Bank", "bankLine": true },
        { "account": "Expenses:Rent", "bankLine": false },
    ]);
    assert_eq!(posted["journalPage"]["entries"][0]["postings"], lines);
    // Its rows are A's alone, and B holds the entry to a bank entry's rules.
    assert_eq!(pending(&nodes[0])["total"], 2);
    assert_eq!(pending(&nodes[1])["total"], 0);
    assert_eq!(pending(&nodes[2])["total"], 0);
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok code } }";
    let voided = acme_data(&nodes[1], void, json!({ "txids": [rent] }));
    let refused = json!({ "ok": false, "code": "NOT_VOIDABLE" });
    assert_eq!(voided["voidTransactions"][0], refused);

    // C deletes it: the row waits for its server, and A has it back.
    let deleted = acme_data(
        &nodes[2],
        "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items)
            { ok bankOutcome } }",
        json!({ "items": [{ "txid": rent }] }),
    );
    let elsewhere = json!({ "ok": true, "bankOutcome": "WAITING_FOR_BANK_SERVER" });
    assert_eq!(deleted["deleteTransactions"][0], elsewhere);
    let all_wait = |answer: &Value| answer["data"]["bankInbox"]["total"] == 3;
    once(&nodes[0], inbox, all_wait);

    // The same statement uploaded on B. A books a row again; each of B's
    // rows alike looks like that entry, and its other row like nothing.
    upload(&nodes[1]);
    let rent = book_rent(&nodes[0]);
    let marked = |answer: &Value| {
        let rows = &answer["data"]["bankInbox"]["transactions"];
        rows[0]["possibleDuplicate"]["txid"] == rent.as_str()
    };
    let on_b = once(&nodes[1], inbox, marked);
    let rows = &on_b["data"]["bankInbox"]["transactions"];
    let looks = json!([
        ["RENT", { "txid": rent, "transactionId": null }],
        ["RENT", { "txid": rent, "transactionId": null }],
        ["COFFEE", null],
    ]);
    let shown = json!([
        [rows[0]["description"], rows[0]["possibleDuplicate"]],
        [rows[1]["description"], rows[1]["possibleDuplicate"]],
        [rows[2]["description"], rows[2]["possibleDuplicate"]],
    ]);
    assert_eq!(shown, looks, "{on_b}");
    // On A the entry is of a row of its own statement: the row alike that
    // still waits there is another payment, and looks like nothing.
    let on_a = pending(&nodes[0]);
    assert_eq!(on_a["total"], 2, "{on_a}");
    assert_eq!(on_a["transactions"][0]["description"], "RENT", "{on_a}");
    assert_eq!(
        on_a["transactions"][0]["possibleDuplicate"],
        Value::Null,
        "{on_a}"
    );
    for node in &nodes {
        let body = acme(node, "{ verify { ok quarantined } }");
        let verified = json!({ "ok": true, "quarantined": [] });
        assert_eq!(body["data"]["verify"], verified, "{body}");
    }
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// The answers of every server of `nodes` to `query`, once `holds` is true
/// of each and each server's answer is settled: they must be the same, and
/// one is given back.
fn alike_on(nodes: &[Node], query: &str, holds: &dyn Fn(&Value) -> bool) -> Value {
    let answers: Vec<Value> = nodes
        .iter()
        .map(|node| settled(node, query, holds)["data"].clone())
        .collect();
    assert_eq!(answers[0], answers[1], "A and B: {query}");
    assert_eq!(answers[0], answers[2], "A and C: {query}");
    answers[0].clone()
}

/// 018 unit 5: a match is the company's on every server, on the shipped
/// binary. A cheque typed on B is what A's Pending suggests for the row of a
/// statement uploaded on A, whose rows are A's alone. A matches it: every
/// server has the entry among those from the bank, on its own date, its
/// bank line saying which row it is and what the bank said. B may not void
/// it, and B's edit keeps the line's keys. C takes the match off: the row
/// waits for its server, and A has it back as the bank sent it. Then a
/// match made on A and two edits made on B, each with the other servers
/// stopped: the match loses, every server settles on B's entry with no row,
/// and A has the row back, so no row is lost. Matched again, it stands. A
/// transfer typed on C takes a row from each account in one call on A; B
/// deletes it and is told each row waits for its server, and A has both
/// back. B has the same books after a restart.
///
/// Bug-catch: MB-R30 (a row whose match is off not put back): the row C's
/// unmatch sends back never reaches A's Pending.
#[test]
fn a_match_is_the_companys_on_every_server() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let chart: Vec<Value> = ["Assets:Bank", "Assets:Savings", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let accounts = |answer: &Value| answer["data"]["accounts"].as_array().map(Vec::len) == Some(3);
    alike_on(&nodes, "{ accounts { name } }", &accounts);

    let usd = |number: &str| json!({ "number": number, "currency": "USD" });
    let entered = |node: &Node, date: &str, narration: &str, lines: [(&str, &str); 2]| {
        let lines: Vec<Value> = lines
            .iter()
            .map(|(account, number)| json!({ "account": account, "amount": usd(number) }))
            .collect();
        let entry = json!({ "date": date, "narration": narration, "postings": lines });
        let answer = acme_data(
            node,
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
            json!({ "input": entry }),
        );
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let rent = [("Expenses:Rent", "900.00"), ("Assets:Bank", "-900.00")];
    let cheque = entered(&nodes[1], "2026-02-25", "Cheque 101", rent);
    let journal_of = |count: usize| {
        move |answer: &Value| answer["data"]["journal"].as_array().map(Vec::len) == Some(count)
    };
    alike_on(&nodes, "{ journal { narration } }", &journal_of(1));

    // The statements of both accounts, uploaded on A: their rows are A's.
    let upload = |account: &str, rows: Value| {
        acme_data(
            &nodes[0],
            "mutation($account: String!, $rows: [StatementRow!]!) { uploadBankStatement(
                ledgerAccount: $account, name: \"march.csv\", rows: $rows) { added } }",
            json!({ "account": account, "rows": rows }),
        );
    };
    let row = |date: &str, number: &str, description: &str| json!({ "date": date, "amount": number, "currency": "USD", "description": description });
    upload(
        "Assets:Bank",
        json!([
            row("2026-03-01", "-900.00", "CHECK 101"),
            row("2026-03-09", "-500.00", "TO SAVINGS")
        ]),
    );
    upload(
        "Assets:Savings",
        json!([row("2026-03-10", "500.00", "FROM CHECKING")]),
    );
    let inbox = "{ bankInbox { total transactions { transactionId description date
        suggestedMatches { txid line } } } }";
    let pending = |node: &Node| acme(node, inbox)["data"]["bankInbox"].clone();
    let waiting = |page: &Value, description: &str| {
        let rows = page["transactions"].as_array().expect("rows");
        let mut rows = rows.iter();
        let row = rows.find(|row| row["description"] == description);
        row.unwrap_or_else(|| panic!("{description}: {page}"))
            .clone()
    };
    let on_a = pending(&nodes[0]);
    assert_eq!(on_a["total"], 3, "{on_a}");
    let rent_row = waiting(&on_a, "CHECK 101");
    // What B typed is what A's Pending says the row may be.
    let suggested = json!([{ "txid": cheque, "line": 1 }]);
    assert_eq!(rent_row["suggestedMatches"], suggested, "{on_a}");
    let rent_row = rent_row["transactionId"]
        .as_str()
        .expect("a row")
        .to_owned();
    assert_eq!(pending(&nodes[1])["total"], 0);
    assert_eq!(pending(&nodes[2])["total"], 0);
    let elsewhere = acme(
        &nodes[1],
        &format!(r#"{{ bankMatchCandidates(transactionId: "{rent_row}") {{ total }} }}"#),
    );
    let code = &elsewhere["errors"][0]["extensions"]["code"];
    assert_eq!(code, "NOT_IN_INBOX", "{elsewhere}");

    // A matches it: the company's, on every server.
    let matched_to = |node: &Node, items: Value| -> Vec<String> {
        let answer = acme_data(
            node,
            "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items)
                { ok txid code } }",
            json!({ "items": items }),
        );
        let made = answer["matchBankTransactions"].as_array().expect("answers");
        let made = made.iter().map(|made| {
            assert_eq!(made["ok"], true, "{answer}");
            made["txid"].as_str().expect("a txid").to_owned()
        });
        made.collect()
    };
    let matched = matched_to(
        &nodes[0],
        json!([{ "transactionId": rent_row, "txid": cheque }]),
    )
    .remove(0);
    let books = format!(
        r#"{{ journalPage(fromBank: true) {{ total entries {{ txid date narration links
            postings {{ account bankLine metadata {{ key value }} }} }} }}
        entryHistory(txid: "{cheque}") {{ currentTxid changes {{ kind applied }} }}
        account(name: "Assets:Bank") {{ balances {{ number }} }}
        deletedEntries {{ total }} verify {{ ok quarantined }} }}"#
    );
    let current = |version: &str| {
        let version = version.to_owned();
        move |answer: &Value| answer["data"]["entryHistory"]["currentTxid"] == version.as_str()
    };
    let changed = |books: &Value, kind: &str, applied: bool| {
        let changes = books["entryHistory"]["changes"]
            .as_array()
            .expect("changes");
        let mut changes = changes.iter();
        changes.any(|change| change["kind"] == kind && change["applied"] == applied)
    };
    let on_all = alike_on(&nodes, &books, &current(&matched));
    assert!(changed(&on_all, "MATCHED", true), "{on_all}");
    let link = format!("bankfile-{rent_row}");
    let as_matched = json!({ "txid": matched, "date": "2026-02-25", "narration": "Cheque 101",
        "links": [link],
        "postings": [
            { "account": "Expenses:Rent", "bankLine": false, "metadata": [] },
            { "account": "Assets:Bank", "bankLine": true, "metadata": [
                { "key": "bank-date", "value": "2026-03-01" },
                { "key": "bank-description", "value": "CHECK 101" },
                { "key": "bank-row", "value": link },
            ] },
        ] });
    assert_eq!(on_all["journalPage"]["total"], 1, "{on_all}");
    assert_eq!(on_all["journalPage"]["entries"][0], as_matched, "{on_all}");
    assert_eq!(pending(&nodes[0])["total"], 2);

    // B holds it to a bank entry's rules, and B's edit, sent with the link
    // and without the line's keys, keeps them.
    let void = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok code } }";
    let voided = acme_data(&nodes[1], void, json!({ "txids": [matched] }));
    let refused = json!({ "ok": false, "code": "NOT_VOIDABLE" });
    assert_eq!(voided["voidTransactions"][0], refused);
    let edit = |node: &Node, version: &str, narration: &str, links: &[&str]| {
        let lines: Vec<Value> = rent
            .iter()
            .map(|(account, number)| json!({ "account": account, "amount": usd(number) }))
            .collect();
        let entry = json!({ "date": "2026-02-25", "narration": narration, "links": links,
            "postings": lines });
        let answer = acme_data(
            node,
            "mutation($txid: TxId!, $input: TransactionInput!) {
                editTransaction(txid: $txid, input: $input) { txid } }",
            json!({ "txid": version, "input": entry }),
        );
        let edited = answer["editTransaction"]["txid"].as_str();
        edited.expect("a txid").to_owned()
    };
    let edited = edit(&nodes[1], &matched, "Cheque 101, March", &[&link]);
    let on_all = alike_on(&nodes, &books, &current(&edited));
    let lines = &on_all["journalPage"]["entries"][0]["postings"];
    assert_eq!(lines, &as_matched["postings"], "{on_all}");

    // C takes the match off: the row waits for its server, and A has it back.
    let unmatched = acme_data(
        &nodes[2],
        "mutation($items: [UnmatchInput!]!) { unmatchBankTransactions(items: $items)
            { ok code currentTxid bankOutcome } }",
        json!({ "items": [{ "txid": edited, "transactionId": rent_row }] }),
    );
    let unmatched = &unmatched["unmatchBankTransactions"][0];
    assert_eq!(unmatched["ok"], true, "{unmatched}");
    assert_eq!(unmatched["bankOutcome"], "WAITING_FOR_BANK_SERVER");
    let unmatched = unmatched["currentTxid"]
        .as_str()
        .expect("a txid")
        .to_owned();
    let three_wait = |answer: &Value| answer["data"]["bankInbox"]["total"] == 3;
    let back = once(&nodes[0], inbox, three_wait);
    let back = waiting(&back["data"]["bankInbox"], "CHECK 101");
    let as_sent = json!({ "transactionId": rent_row, "description": "CHECK 101",
        "date": "2026-03-01", "suggestedMatches": [{ "txid": unmatched, "line": 1 }] });
    assert_eq!(back, as_sent);
    let on_all = alike_on(&nodes, &books, &current(&unmatched));
    assert!(changed(&on_all, "UNMATCHED", true), "{on_all}");
    assert_eq!(on_all["journalPage"]["total"], 0, "{on_all}");

    // A match made on A, and two edits made on B, each with the other
    // servers stopped: the later change is B's, and the match loses.
    assert_eq!(nodes[1].stop().code(), Some(0));
    assert_eq!(nodes[2].stop().code(), Some(0));
    let item = json!([{ "transactionId": rent_row, "txid": unmatched }]);
    matched_to(&nodes[0], item);
    assert_eq!(pending(&nodes[0])["total"], 2);
    assert_eq!(nodes[0].stop().code(), Some(0));
    nodes[1]
        .start("b-alone")
        .unwrap_or_else(|log| panic!("boot b alone: {log}"));
    let once_on_b = edit(&nodes[1], &unmatched, "Edited on B", &[]);
    let twice_on_b = edit(&nodes[1], &once_on_b, "Edited again on B", &[]);
    for (index, label) in [(0, "a-again"), (2, "c-again")] {
        nodes[index]
            .start(label)
            .unwrap_or_else(|log| panic!("boot {label}: {log}"));
    }
    let lost = |answer: &Value| {
        let history = &answer["data"]["entryHistory"];
        let matches = history["changes"].as_array().map(|changes| {
            let changes = changes.iter();
            changes.filter(|change| change["kind"] == "MATCHED").count()
        });
        history["currentTxid"] == twice_on_b.as_str() && matches == Some(2)
    };
    let on_all = alike_on(&nodes, &books, &lost);
    assert!(changed(&on_all, "MATCHED", false), "{on_all}");
    assert_eq!(on_all["journalPage"]["total"], 0, "{on_all}");
    // No row is lost: the entry has none, and A has it back in Pending.
    let back = once(&nodes[0], inbox, three_wait);
    let back = waiting(&back["data"]["bankInbox"], "CHECK 101");
    let suggested = json!([{ "txid": twice_on_b, "line": 1 }]);
    assert_eq!(back["suggestedMatches"], suggested, "{back}");
    // Matched again, it stands.
    let item = json!([{ "transactionId": rent_row, "txid": twice_on_b }]);
    let stands = matched_to(&nodes[0], item).remove(0);
    let on_all = alike_on(&nodes, &books, &current(&stands));
    assert_eq!(on_all["journalPage"]["total"], 1, "{on_all}");

    // A transfer typed on C takes a row from each account, in one call on A.
    let between = [("Assets:Bank", "-500.00"), ("Assets:Savings", "500.00")];
    let transfer = entered(&nodes[2], "2026-03-09", "To savings", between);
    alike_on(&nodes, "{ journal { narration } }", &journal_of(2));
    let on_a = pending(&nodes[0]);
    let rows: Vec<Value> = ["TO SAVINGS", "FROM CHECKING"]
        .iter()
        .map(|description| waiting(&on_a, description)["transactionId"].clone())
        .collect();
    let items = json!([
        { "transactionId": rows[0], "txid": transfer },
        { "transactionId": rows[1], "txid": transfer },
    ]);
    let both = matched_to(&nodes[0], items).remove(1);
    let with_both = |answer: &Value| {
        let entries = answer["data"]["journalPage"]["entries"].as_array();
        entries.is_some_and(|entries| entries.iter().any(|entry| entry["txid"] == both.as_str()))
    };
    let on_all = alike_on(&nodes, &books, &with_both);
    assert_eq!(on_all["journalPage"]["total"], 2, "{on_all}");
    let entries = on_all["journalPage"]["entries"]
        .as_array()
        .expect("entries");
    let mut entries = entries.iter();
    let transfer = entries.find(|entry| entry["txid"] == both.as_str());
    let transfer = transfer.unwrap_or_else(|| panic!("the transfer: {on_all}"));
    let of_the_bank: Vec<&Value> = transfer["postings"]
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| &line["bankLine"])
        .collect();
    assert_eq!(of_the_bank, [&json!(true), &json!(true)], "{transfer}");
    assert_eq!(pending(&nodes[0])["total"], 0);

    // B deletes it, and is told each row waits for its server; A has both.
    let deleted = acme_data(
        &nodes[1],
        "mutation($items: [DeleteInput!]!) { deleteTransactions(items: $items)
            { ok bankOutcome bankOutcomes { transactionId outcome } } }",
        json!({ "items": [{ "txid": both }] }),
    );
    let deleted = &deleted["deleteTransactions"][0];
    assert_eq!(deleted["ok"], true, "{deleted}");
    assert_eq!(deleted["bankOutcome"], "WAITING_FOR_BANK_SERVER");
    let mut outcomes: Vec<(String, String)> = deleted["bankOutcomes"]
        .as_array()
        .expect("outcomes")
        .iter()
        .map(|outcome| {
            let row = outcome["transactionId"].as_str().expect("a row");
            let outcome = outcome["outcome"].as_str().expect("an outcome");
            (row.to_owned(), outcome.to_owned())
        })
        .collect();
    outcomes.sort();
    let mut each: Vec<(String, String)> = rows
        .iter()
        .map(|row| {
            let row = row.as_str().expect("a row").to_owned();
            (row, "WAITING_FOR_BANK_SERVER".to_owned())
        })
        .collect();
    each.sort();
    assert_eq!(outcomes, each);
    let two_wait = |answer: &Value| answer["data"]["bankInbox"]["total"] == 2;
    once(&nodes[0], inbox, two_wait);
    let one_deleted = |answer: &Value| answer["data"]["deletedEntries"]["total"] == 1;
    let on_all = alike_on(&nodes, &books, &one_deleted);
    assert_eq!(on_all["journalPage"]["total"], 1, "{on_all}");
    assert_eq!(
        on_all["verify"],
        json!({ "ok": true, "quarantined": [] }),
        "{on_all}"
    );

    // B after a restart has the same books.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-restarted")
        .unwrap_or_else(|log| panic!("boot b again: {log}"));
    assert_eq!(acme(&nodes[1], &books)["data"], on_all, "B after a restart");
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// `setCleared` for `lines`, each `(txid, line, cleared)`, on `node`: every
/// one must be done.
fn set_cleared(node: &Node, lines: &[(&str, usize, bool)]) {
    let lines: Vec<Value> = lines
        .iter()
        .map(|(entry, line, cleared)| json!({ "txid": entry, "line": line, "cleared": cleared }))
        .collect();
    let answer = acme_data(
        node,
        "mutation($lines: [ClearedLineInput!]!) { setCleared(lines: $lines) { ok code } }",
        json!({ "lines": lines }),
    );
    let done = answer["setCleared"].as_array().expect("answers");
    assert!(done.iter().all(|line| line["ok"] == true), "{answer}");
}

/// The entries of a `journal { narration postings { cleared } }` answer whose
/// second line is cleared, by narration, sorted.
fn ticked(answer: &Value) -> Vec<String> {
    with_status(answer, "CLEARED")
}

/// The entries of a `journal { narration postings { cleared } }` answer whose
/// second line is of `status`, by narration, sorted.
fn with_status(answer: &Value, status: &str) -> Vec<String> {
    let journal = answer["data"]["journal"].as_array();
    let entries = journal.map(|entries| entries.iter()).into_iter().flatten();
    let ticked = entries.filter(|entry| entry["postings"][1]["cleared"] == status);
    let narrations = ticked.filter_map(|entry| entry["narration"].as_str());
    let mut narrations: Vec<String> = narrations.map(str::to_owned).collect();
    narrations.sort();
    narrations
}

/// 019 unit 3: cleared marks are the company's on every server, on the
/// shipped binary. A tick made on A shows on B and C. Then A alone ticks two
/// cheques and unticks the first, and B alone ticks a third, unticks and
/// ticks the first again, rewords one A ticked and changes the amount of the
/// other, while C is away: together again all three have the first ticked
/// (B's tick is the later), the reworded one ticked (a mark is its line's,
/// not a version's), the third ticked, and the one whose amount changed not
/// ticked. C, back from being away, unticks the third for all. B puts the
/// amount back and the tick is there again. Every server verifies, and B has
/// the same after a restart.
///
/// Bug-catch: CM-R32 (a peer's record of marks not taken into what a server
/// reads): the tick made on A never shows on B.
#[test]
fn cleared_marks_are_the_companys_on_every_server() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let accounts = |answer: &Value| answer["data"]["accounts"].as_array().map(Vec::len) == Some(2);
    alike_on(&nodes, "{ accounts { name } }", &accounts);

    let cheque = |narration: &str, number: &str| {
        json!({ "date": "2026-03-01", "narration": narration, "postings": [
            { "account": "Expenses:Rent", "amount": { "number": number, "currency": "USD" } },
            { "account": "Assets:Bank",
                "amount": { "number": format!("-{number}"), "currency": "USD" } } ] })
    };
    let entered = |node: &Node, narration: &str, number: &str| {
        let answer = acme_data(
            node,
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
            json!({ "input": cheque(narration, number) }),
        );
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let edited = |node: &Node, from: &str, narration: &str, number: &str| {
        let answer = acme_data(
            node,
            "mutation($txid: TxId!, $input: TransactionInput!) {
                editTransaction(txid: $txid, input: $input) { txid } }",
            json!({ "txid": from, "input": cheque(narration, number) }),
        );
        let edited = answer["editTransaction"]["txid"].as_str();
        edited.expect("a txid").to_owned()
    };
    let first = entered(&nodes[1], "Cheque 101", "900.00");
    let second = entered(&nodes[1], "Cheque 102", "75.00");
    let third = entered(&nodes[1], "Cheque 103", "12.00");
    let fourth = entered(&nodes[1], "Cheque 104", "40.00");
    let books = "{ journal { narration txid postings { amount { number } cleared } }
        verify { ok quarantined } }";
    // Once every server has `entries` entries, these of them ticked.
    let says = |entries: usize, ticks: &[&str]| {
        let ticks: Vec<String> = ticks.iter().map(|tick| (*tick).to_owned()).collect();
        move |answer: &Value| {
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(entries) && ticked(answer) == ticks
        }
    };
    alike_on(&nodes, books, &says(4, &[]));

    // A tick made on A shows on every server.
    set_cleared(&nodes[0], &[(&first, 1, true)]);
    alike_on(&nodes, books, &says(4, &["Cheque 101"]));

    // Apart. A alone: two ticked, the first unticked.
    assert_eq!(nodes[1].stop().code(), Some(0));
    assert_eq!(nodes[2].stop().code(), Some(0));
    set_cleared(
        &nodes[0],
        &[(&second, 1, true), (&fourth, 1, true), (&first, 1, false)],
    );
    assert_eq!(nodes[0].stop().code(), Some(0));
    // B alone: the third ticked; the first unticked and ticked, twice over,
    // so that its tick is later than A's untick; one of A's reworded, the
    // other given another amount.
    nodes[1]
        .start("b-alone")
        .unwrap_or_else(|log| panic!("boot b alone: {log}"));
    set_cleared(&nodes[1], &[(&third, 1, true)]);
    for on in [false, true, false, true] {
        set_cleared(&nodes[1], &[(&first, 1, on)]);
    }
    edited(&nodes[1], &second, "Cheque 102, March", "75.00");
    let dearer = edited(&nodes[1], &fourth, "Cheque 104", "45.00");
    for (index, label) in [(0, "a-again"), (2, "c-again")] {
        nodes[index]
            .start(label)
            .unwrap_or_else(|log| panic!("boot {label}: {log}"));
    }
    let together = ["Cheque 101", "Cheque 102, March", "Cheque 103"];
    let on_all = alike_on(&nodes, books, &says(4, &together));
    let amounts = on_all["journal"].as_array().expect("the journal").iter();
    let amounts = amounts.map(|entry| entry["postings"][1]["amount"]["number"].clone());
    let amounts: Vec<Value> = amounts.collect();
    assert!(amounts.contains(&json!("-45.00")), "{on_all}");

    // C, away all the while, unticks the third for everyone.
    set_cleared(&nodes[2], &[(&third, 1, false)]);
    alike_on(
        &nodes,
        books,
        &says(4, &["Cheque 101", "Cheque 102, March"]),
    );
    // The amount put back on B: A's tick is on the line again.
    edited(&nodes[1], &dearer, "Cheque 104", "40.00");
    let all_but_the_third = ["Cheque 101", "Cheque 102, March", "Cheque 104"];
    let on_all = alike_on(&nodes, books, &says(4, &all_but_the_third));
    assert_eq!(
        on_all["verify"],
        json!({ "ok": true, "quarantined": [] }),
        "{on_all}"
    );

    // B after a restart has the same.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-restarted")
        .unwrap_or_else(|log| panic!("boot b again: {log}"));
    assert_eq!(acme(&nodes[1], books)["data"], on_all, "B after a restart");
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// 019 unit 3: a server still on the previous release
/// (`GL_NODE_PREVIOUS_BINARY`) keeps a record of cleared marks it doesn't
/// read, and passes it on. Of three servers B runs the previous release. A
/// ticks a cheque while C is stopped, B's file comes to hold the record, A
/// stops, and C, started with only B to hear from, shows the tick. B
/// verifies its books throughout, and shows the ticks itself once it runs
/// this release. Skipped when the variable is unset.
///
/// Bug-catch: a record of marks the previous release refuses, drops or
/// doesn't serve to a peer: C never shows the tick.
#[test]
fn the_previous_release_keeps_cleared_marks_and_passes_them_on() {
    let Some(previous) = std::env::var_os(PREVIOUS_BINARY_VARIABLE)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!(
            "skipped: set {PREVIOUS_BINARY_VARIABLE} to the previous release's gl-node binary"
        );
        return;
    };
    assert!(
        previous.is_file(),
        "{PREVIOUS_BINARY_VARIABLE}: no binary at {}",
        previous.display()
    );
    let directories = three_directories();
    let binaries = [this_binary(), previous, this_binary()];
    let mut nodes = joined_in_acme(servers_of(&directories, binaries));
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let entered = |node: &Node, narration: &str, number: &str| {
        let entry = json!({ "date": "2026-03-01", "narration": narration, "postings": [
            { "account": "Expenses:Rent", "amount": { "number": number, "currency": "USD" } },
            { "account": "Assets:Bank",
                "amount": { "number": format!("-{number}"), "currency": "USD" } } ] });
        let answer = acme_data(
            node,
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
            json!({ "input": entry }),
        );
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let marks = "{ journal { narration postings { cleared } } verify { ok } }";
    // What the previous release can answer: it has no `cleared` to give.
    let plain = "{ journal { narration } verify { ok } }";
    let holds = |entries: usize| {
        move |answer: &Value| {
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(entries) && answer["data"]["verify"]["ok"] == true
        }
    };
    let says = |entries: usize, ticks: &[&str]| {
        let ticks: Vec<String> = ticks.iter().map(|tick| (*tick).to_owned()).collect();
        let holds = holds(entries);
        move |answer: &Value| holds(answer) && ticked(answer) == ticks
    };
    // B's file of the company's books, and how many records of marks it has.
    let file = directories[1]
        .path()
        .canonicalize()
        .expect("canonical")
        .join("data/ledgers/acme/ledger.bean");
    let records_on_the_previous_release = |wanted: usize| {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let held = text.matches("event \"openledger-cleared\"").count();
            if held == wanted {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the previous release's file has {held} records of marks, not {wanted}"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    };

    // With all three up: a tick on A shows on C, and B keeps the record.
    let first = entered(&nodes[0], "Cheque 101", "900.00");
    set_cleared(&nodes[0], &[(&first, 1, true)]);
    once(&nodes[2], marks, says(1, &["Cheque 101"]));
    once(&nodes[1], plain, holds(1));
    records_on_the_previous_release(1);

    // C stopped: a second tick on A reaches B alone. Then A stops, and C
    // has only B to hear it from.
    assert_eq!(nodes[2].stop().code(), Some(0));
    let second = entered(&nodes[0], "Cheque 102", "75.00");
    set_cleared(&nodes[0], &[(&second, 1, true)]);
    once(&nodes[1], plain, holds(2));
    records_on_the_previous_release(2);
    assert_eq!(nodes[0].stop().code(), Some(0));
    nodes[2]
        .start("c-with-b-alone")
        .unwrap_or_else(|log| panic!("boot c with b alone: {log}"));
    let both = ["Cheque 101", "Cheque 102"];
    let on_c = once(&nodes[2], marks, says(2, &both))["data"].clone();
    once(&nodes[1], plain, holds(2));

    // B on this release reads the marks it kept.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1].binary = this_binary();
    nodes[1]
        .start("b-upgraded")
        .unwrap_or_else(|log| panic!("boot b on this release: {log}"));
    assert_eq!(once(&nodes[1], marks, says(2, &both))["data"], on_c);
    for node in nodes.iter_mut().skip(1) {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// `reconcileAccount` on `node`, for `account` in dollars, to a statement
/// dated `date` of `ending`: how many lines it took.
fn reconcile_account(node: &Node, account: &str, date: &str, ending: &str) -> u64 {
    let answer = acme_data(
        node,
        "mutation($account: String!, $date: Date!, $ending: Decimal!) {
            reconcileAccount(account: $account, currency: \"USD\", statementDate: $date,
                endingBalance: $ending) { lines } }",
        json!({ "account": account, "date": date, "ending": ending }),
    );
    let lines = answer["reconcileAccount"]["lines"].as_u64();
    lines.unwrap_or_else(|| panic!("{answer}"))
}

/// 020 unit 3: reconciliations are the company's on every server, on the
/// shipped binary. A statement finished on A shows on B and C, with where
/// the account stands. Then A alone finishes April with cheque 104, and B
/// alone, knowing nothing of that, ticks and unticks cheque 104, rewords
/// it, ticks cheque 103 and finishes an April of its own, while C is away:
/// together again all three have both Aprils' lines reconciled, cheque 104
/// too (a mark made in ignorance takes nothing off, and a reconciliation is
/// its line's, not a version's), one last statement, and a beginning that
/// is off by the same amount on each. With its amount changed on B cheque
/// 104 is no longer reconciled anywhere, and put back it is again. A
/// reconciliation of 1,998 lines made on C, two records, reaches A and B
/// whole. Every server verifies, and B has the same after a restart.
///
/// Bug-catch: RC-R47 (a peer's reconciliation not taken into what a server
/// reads): the statement finished on A never shows on B.
#[test]
fn reconciliations_are_the_companys_on_every_server() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let chart: Vec<Value> = ["Assets:Bank", "Assets:Till", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let accounts = |answer: &Value| answer["data"]["accounts"].as_array().map(Vec::len) == Some(3);
    alike_on(&nodes, "{ accounts { name } }", &accounts);

    // An entry that moves `number` into the bank account, out when negative.
    let entry = |date: &str, narration: &str, number: &str| {
        let other = match number.strip_prefix('-') {
            Some(number) => number.to_owned(),
            None => format!("-{number}"),
        };
        json!({ "date": date, "narration": narration, "postings": [
            { "account": "Expenses:Rent", "amount": { "number": other, "currency": "USD" } },
            { "account": "Assets:Bank", "amount": { "number": number, "currency": "USD" } } ] })
    };
    let append =
        "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";
    let entered = |node: &Node, input: Value| {
        let answer = acme_data(node, append, json!({ "input": input }));
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let edited = |node: &Node, from: &str, input: Value| {
        let answer = acme_data(
            node,
            "mutation($txid: TxId!, $input: TransactionInput!) {
                editTransaction(txid: $txid, input: $input) { txid } }",
            json!({ "txid": from, "input": input }),
        );
        let edited = answer["editTransaction"]["txid"].as_str();
        edited.expect("a txid").to_owned()
    };
    let deposit = entered(&nodes[1], entry("2026-03-01", "Sales", "2000.00"));
    let first = entered(&nodes[1], entry("2026-03-05", "Cheque 101", "-900.00"));
    let second = entered(&nodes[1], entry("2026-03-12", "Cheque 102", "-75.00"));
    let third = entered(&nodes[1], entry("2026-03-20", "Cheque 103", "-12.00"));
    let fourth = entered(&nodes[1], entry("2026-04-05", "Cheque 104", "-40.00"));
    let books = "{ journal { narration postings { amount { number } cleared } }
        reconciling(account: \"Assets:Bank\", currency: \"USD\") { lastStatementDate
            lastEndingBalance { number } beginningBalance { number }
            beginningBalanceOff { number } }
        verify { ok quarantined } }";
    // Once every server has `entries` entries, these of them reconciled.
    let says = |entries: usize, reconciled: &[&str]| {
        let reconciled: Vec<String> = reconciled.iter().map(|name| (*name).to_owned()).collect();
        move |answer: &Value| {
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(entries) && with_status(answer, "RECONCILED") == reconciled
        }
    };
    let number = |amount: &Value| {
        let number = amount["number"]
            .as_str()
            .unwrap_or_else(|| panic!("{amount}"));
        number.parse::<rust_decimal::Decimal>().expect("a number")
    };
    let of = |text: &str| text.parse::<rust_decimal::Decimal>().expect("a number");
    alike_on(&nodes, books, &says(5, &[]));

    // March, finished on A, shows on every server.
    set_cleared(
        &nodes[0],
        &[(&deposit, 1, true), (&first, 1, true), (&second, 1, true)],
    );
    let march = reconcile_account(&nodes[0], "Assets:Bank", "2026-03-31", "1025.00");
    assert_eq!(march, 3);
    let on_all = alike_on(
        &nodes,
        books,
        &says(5, &["Cheque 101", "Cheque 102", "Sales"]),
    );
    let stands = &on_all["reconciling"];
    assert_eq!(stands["lastStatementDate"], "2026-03-31", "{on_all}");
    assert_eq!(number(&stands["lastEndingBalance"]), of("1025.00"));
    assert_eq!(number(&stands["beginningBalance"]), of("1025.00"));
    assert_eq!(number(&stands["beginningBalanceOff"]), of("0"));

    // Apart. A alone: April, with cheque 104.
    assert_eq!(nodes[1].stop().code(), Some(0));
    assert_eq!(nodes[2].stop().code(), Some(0));
    set_cleared(&nodes[0], &[(&fourth, 1, true)]);
    let april = reconcile_account(&nodes[0], "Assets:Bank", "2026-04-30", "985.00");
    assert_eq!(april, 1);
    assert_eq!(nodes[0].stop().code(), Some(0));
    // B alone, knowing nothing of A's April: cheque 104 ticked and unticked,
    // and reworded; cheque 103 ticked, and an April of B's own.
    nodes[1]
        .start("b-alone")
        .unwrap_or_else(|log| panic!("boot b alone: {log}"));
    for on in [true, false] {
        set_cleared(&nodes[1], &[(&fourth, 1, on)]);
    }
    let reworded = entry("2026-04-05", "Cheque 104, April", "-40.00");
    let reworded = edited(&nodes[1], &fourth, reworded);
    set_cleared(&nodes[1], &[(&third, 1, true)]);
    let other_april = reconcile_account(&nodes[1], "Assets:Bank", "2026-04-30", "1013.00");
    assert_eq!(other_april, 1);
    for (index, label) in [(0, "a-again"), (2, "c-again")] {
        nodes[index]
            .start(label)
            .unwrap_or_else(|log| panic!("boot {label}: {log}"));
    }
    let every = [
        "Cheque 101",
        "Cheque 102",
        "Cheque 103",
        "Cheque 104, April",
        "Sales",
    ];
    alike_on(&nodes, books, &says(5, &every));
    // B's untick of cheque 104 has reached A and C too: each one's file
    // holds the record, and the cheque is reconciled all the same.
    for directory in [&directories[0], &directories[2]] {
        let file = directory.path().canonicalize().expect("canonical");
        let file = file.join("data/ledgers/acme/ledger.bean");
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            if text.contains("\n  uncleared: \"") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "B's untick never reached {}",
                file.display()
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    let on_all = alike_on(&nodes, books, &says(5, &every));
    // Both Aprils stand: the five lines come to 973, which is neither
    // statement's ending balance, and every server says by how much.
    let stands = &on_all["reconciling"];
    assert_eq!(stands["lastStatementDate"], "2026-04-30", "{on_all}");
    assert_eq!(number(&stands["beginningBalance"]), of("973.00"));
    let last = number(&stands["lastEndingBalance"]);
    assert!(last == of("985.00") || last == of("1013.00"), "{on_all}");
    assert_eq!(number(&stands["beginningBalanceOff"]), of("973.00") - last);

    // Another amount on B: no longer reconciled, anywhere. Put back: again.
    let dearer = entry("2026-04-05", "Cheque 104, April", "-45.00");
    let dearer = edited(&nodes[1], &reworded, dearer);
    let but_the_fourth = ["Cheque 101", "Cheque 102", "Cheque 103", "Sales"];
    alike_on(&nodes, books, &says(5, &but_the_fourth));
    let back = entry("2026-04-05", "Cheque 104, April", "-40.00");
    edited(&nodes[1], &dearer, back);
    alike_on(&nodes, books, &says(5, &every));

    // A reconciliation of two records, made on C: 1,998 lines of the till.
    let till = "{ registerPage(account: \"Assets:Till\", cleared: [RECONCILED], limit: 1)
        { total } }";
    for batch in 1..=2 {
        let cent = json!({ "account": "Assets:Till",
            "amount": { "number": "0.01", "currency": "USD" } });
        let mut lines = vec![cent; 999];
        lines.push(json!({ "account": "Expenses:Rent",
            "amount": { "number": "-9.99", "currency": "USD" } }));
        let input = json!({ "date": "2026-03-10", "narration": format!("Till {batch}"),
            "postings": lines });
        let counted = entered(&nodes[2], input);
        let its_lines: Vec<(&str, usize, bool)> = (0..999)
            .map(|line| (counted.as_str(), line, true))
            .collect();
        set_cleared(&nodes[2], &its_lines);
    }
    let counted = reconcile_account(&nodes[2], "Assets:Till", "2026-03-31", "19.98");
    assert_eq!(counted, 1_998);
    let whole = |answer: &Value| answer["data"]["registerPage"]["total"] == 1_998;
    alike_on(&nodes, till, &whole);
    let with_the_till = [
        "Cheque 101",
        "Cheque 102",
        "Cheque 103",
        "Cheque 104, April",
        "Sales",
        "Till 1",
        "Till 2",
    ];
    let on_all = alike_on(&nodes, books, &says(7, &with_the_till));
    assert_eq!(
        on_all["verify"],
        json!({ "ok": true, "quarantined": [] }),
        "{on_all}"
    );

    // B after a restart has the same.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-restarted")
        .unwrap_or_else(|log| panic!("boot b again: {log}"));
    assert_eq!(acme(&nodes[1], books)["data"], on_all, "B after a restart");
    assert_eq!(
        acme(&nodes[1], till)["data"]["registerPage"]["total"],
        1_998
    );
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// 020 unit 3: a server still on the previous release
/// (`GL_NODE_PREVIOUS_BINARY`) keeps a reconciliation's record it doesn't
/// read, and passes it on. Of three servers B runs the previous release. A
/// finishes a statement while C is stopped, B's file comes to hold the
/// record, A stops, and C, started with only B to hear from, shows the
/// lines as reconciled. B verifies its books throughout, and shows them
/// itself once it runs this release. Skipped when the variable is unset.
///
/// Bug-catch: a reconciliation the previous release refuses, drops or
/// doesn't serve to a peer: C never shows the second statement's line.
#[test]
fn the_previous_release_keeps_reconciliations_and_passes_them_on() {
    let Some(previous) = std::env::var_os(PREVIOUS_BINARY_VARIABLE)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!(
            "skipped: set {PREVIOUS_BINARY_VARIABLE} to the previous release's gl-node binary"
        );
        return;
    };
    assert!(
        previous.is_file(),
        "{PREVIOUS_BINARY_VARIABLE}: no binary at {}",
        previous.display()
    );
    let directories = three_directories();
    let binaries = [this_binary(), previous, this_binary()];
    let mut nodes = joined_in_acme(servers_of(&directories, binaries));
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let entered = |node: &Node, date: &str, narration: &str, number: &str| {
        let entry = json!({ "date": date, "narration": narration, "postings": [
            { "account": "Expenses:Rent", "amount": { "number": number, "currency": "USD" } },
            { "account": "Assets:Bank",
                "amount": { "number": format!("-{number}"), "currency": "USD" } } ] });
        let answer = acme_data(
            node,
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
            json!({ "input": entry }),
        );
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let lines = "{ journal { narration postings { cleared } } verify { ok } }";
    // What the previous release can answer: it has no `cleared` to give.
    let plain = "{ journal { narration } verify { ok } }";
    let holds = |entries: usize| {
        move |answer: &Value| {
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(entries) && answer["data"]["verify"]["ok"] == true
        }
    };
    let says = |entries: usize, reconciled: &[&str]| {
        let reconciled: Vec<String> = reconciled.iter().map(|name| (*name).to_owned()).collect();
        let holds = holds(entries);
        move |answer: &Value| holds(answer) && with_status(answer, "RECONCILED") == reconciled
    };
    // B's file of the company's books, and how many reconciliations it has.
    let file = directories[1]
        .path()
        .canonicalize()
        .expect("canonical")
        .join("data/ledgers/acme/ledger.bean");
    let records_on_the_previous_release = |wanted: usize| {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let held = text.matches("event \"openledger-reconciled\"").count();
            if held == wanted {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the previous release's file has {held} reconciliations, not {wanted}"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    };

    // With all three up: March finished on A shows on C, and B keeps the
    // record.
    let first = entered(&nodes[0], "2026-03-05", "Cheque 101", "900.00");
    set_cleared(&nodes[0], &[(&first, 1, true)]);
    let march = reconcile_account(&nodes[0], "Assets:Bank", "2026-03-31", "-900.00");
    assert_eq!(march, 1);
    once(&nodes[2], lines, says(1, &["Cheque 101"]));
    once(&nodes[1], plain, holds(1));
    records_on_the_previous_release(1);

    // C stopped: April finished on A reaches B alone. Then A stops, and C
    // has only B to hear it from.
    assert_eq!(nodes[2].stop().code(), Some(0));
    let second = entered(&nodes[0], "2026-04-05", "Cheque 102", "75.00");
    set_cleared(&nodes[0], &[(&second, 1, true)]);
    let april = reconcile_account(&nodes[0], "Assets:Bank", "2026-04-30", "-975.00");
    assert_eq!(april, 1);
    once(&nodes[1], plain, holds(2));
    records_on_the_previous_release(2);
    assert_eq!(nodes[0].stop().code(), Some(0));
    nodes[2]
        .start("c-with-b-alone")
        .unwrap_or_else(|log| panic!("boot c with b alone: {log}"));
    let both = ["Cheque 101", "Cheque 102"];
    let on_c = once(&nodes[2], lines, says(2, &both))["data"].clone();
    once(&nodes[1], plain, holds(2));

    // B on this release reads the reconciliations it kept.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1].binary = this_binary();
    nodes[1]
        .start("b-upgraded")
        .unwrap_or_else(|log| panic!("boot b on this release: {log}"));
    assert_eq!(once(&nodes[1], lines, says(2, &both))["data"], on_c);
    for node in nodes.iter_mut().skip(1) {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// `reconcileAccount` on `node`, for `account` in dollars, to a statement
/// dated `date` of `ending`: the reconciliation's id.
fn reconciled_as(node: &Node, account: &str, date: &str, ending: &str) -> String {
    let answer = acme_data(
        node,
        "mutation($account: String!, $date: Date!, $ending: Decimal!) {
            reconcileAccount(account: $account, currency: \"USD\", statementDate: $date,
                endingBalance: $ending) { id } }",
        json!({ "account": account, "date": date, "ending": ending }),
    );
    let identifier = answer["reconcileAccount"]["id"].as_str();
    identifier.unwrap_or_else(|| panic!("{answer}")).to_owned()
}

/// `undoReconciliation` of `identifier` on `node`, `expected` being what
/// the person was shown: the ids it undid, and whether each reads undone.
fn undo_reconciliation(node: &Node, identifier: &str, expected: &[&str]) -> Value {
    let answer = acme_data(
        node,
        "mutation($id: String!, $expected: [String!]!) {
            undoReconciliation(id: $id, expected: $expected) { id undone } }",
        json!({ "id": identifier, "expected": expected }),
    );
    answer["undoReconciliation"].clone()
}

/// 022 unit 3: undos and set-backs are the company's on every server, on
/// the shipped binary. March finished on A and undone on B: no server has
/// it reconciled, and each lists it undone. Finished again on C. Then A
/// alone undoes it, and B alone, knowing nothing of that, finishes April
/// with cheque 103 and sets back cheque 101, while C is away: together
/// again all three have March undone twice, April standing (an undo names
/// what it undoes, and April wasn't among them), cheque 101 unticked, the
/// deposit and cheque 102 still ticked, and a beginning that is off by the
/// same amount on each; March's report on each has the same set-back of
/// cheque 101, by how much and when. (Who is null with the operator key;
/// the GraphQL tests show it.) C sets back cheque 103, and April's report
/// on each says so. A finishes May after the set-back, cheque 103 on it
/// again: every line is reconciled and the beginning is right. Every
/// server verifies, and B has the same after a restart.
///
/// Bug-catch: RC-R95 (a peer's undo not taken into what a server reads):
/// the undo made on B never shows on A or C.
#[test]
fn undos_and_set_backs_are_the_companys_on_every_server() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let accounts = |answer: &Value| answer["data"]["accounts"].as_array().map(Vec::len) == Some(2);
    alike_on(&nodes, "{ accounts { name } }", &accounts);

    // An entry that moves `number` into the bank account, out when negative.
    let entered = |node: &Node, date: &str, narration: &str, number: &str| {
        let other = match number.strip_prefix('-') {
            Some(number) => number.to_owned(),
            None => format!("-{number}"),
        };
        let entry = json!({ "date": date, "narration": narration, "postings": [
            { "account": "Expenses:Rent", "amount": { "number": other, "currency": "USD" } },
            { "account": "Assets:Bank", "amount": { "number": number, "currency": "USD" } } ] });
        let answer = acme_data(
            node,
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
            json!({ "input": entry }),
        );
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let deposit = entered(&nodes[1], "2026-03-01", "Sales", "2000.00");
    let first = entered(&nodes[1], "2026-03-05", "Cheque 101", "-900.00");
    let second = entered(&nodes[1], "2026-03-12", "Cheque 102", "-75.00");
    let third = entered(&nodes[1], "2026-03-20", "Cheque 103", "-12.00");
    let books = "{ journal { narration postings { cleared } }
        reconciling(account: \"Assets:Bank\", currency: \"USD\") { lastStatementDate
            lastEndingBalance { number } beginningBalance { number }
            beginningBalanceOff { number } }
        reconciliations(account: \"Assets:Bank\") { id undone undoneAt finishedAt }
        lastStatements { id }
        verify { ok quarantined } }";
    // Once every server has these lines reconciled and these ticked, and
    // lists the account's reconciliations, the latest first, undone or not
    // as `undone` says.
    let says = |reconciled: &[&str], ticked: &[&str], undone: &[bool]| {
        let owned = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        let (reconciled, ticked, undone) = (owned(reconciled), owned(ticked), undone.to_vec());
        move |answer: &Value| {
            let listed = answer["data"]["reconciliations"].as_array();
            let listed = listed.map(|listed| listed.iter());
            let listed: Vec<bool> = listed
                .into_iter()
                .flatten()
                .map(|listed| listed["undone"] == true)
                .collect();
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(4)
                && with_status(answer, "RECONCILED") == reconciled
                && with_status(answer, "CLEARED") == ticked
                && listed == undone
        }
    };
    let number = |amount: &Value| {
        let number = amount["number"]
            .as_str()
            .unwrap_or_else(|| panic!("{amount}"));
        number.parse::<rust_decimal::Decimal>().expect("a number")
    };
    let of = |text: &str| text.parse::<rust_decimal::Decimal>().expect("a number");
    let identifiers = |answer: &Value, list: &str| -> Vec<String> {
        let listed = answer[list].as_array().expect("a list").iter();
        let listed = listed.map(|listed| listed["id"].as_str().expect("an id").to_owned());
        listed.collect()
    };
    alike_on(&nodes, books, &says(&[], &[], &[]));

    // March, finished on A and undone on B: its lines are ticked, and no
    // more, everywhere.
    let march_lines = ["Cheque 101", "Cheque 102", "Sales"];
    set_cleared(
        &nodes[0],
        &[(&deposit, 1, true), (&first, 1, true), (&second, 1, true)],
    );
    let march = reconciled_as(&nodes[0], "Assets:Bank", "2026-03-31", "1025.00");
    alike_on(&nodes, books, &says(&march_lines, &[], &[false]));
    let undone = undo_reconciliation(&nodes[1], &march, &[&march]);
    assert_eq!(undone, json!([{ "id": march, "undone": true }]));
    let on_all = alike_on(&nodes, books, &says(&[], &march_lines, &[true]));
    assert_eq!(on_all["lastStatements"], json!([]), "{on_all}");
    assert_eq!(on_all["reconciling"]["lastStatementDate"], Value::Null);
    assert!(
        on_all["reconciliations"][0]["undoneAt"].is_string(),
        "{on_all}"
    );

    // Finished again on C.
    let march_again = reconciled_as(&nodes[2], "Assets:Bank", "2026-03-31", "1025.00");
    alike_on(&nodes, books, &says(&march_lines, &[], &[false, true]));

    // Apart. A alone: March undone again.
    assert_eq!(nodes[1].stop().code(), Some(0));
    assert_eq!(nodes[2].stop().code(), Some(0));
    let undone = undo_reconciliation(&nodes[0], &march_again, &[&march_again]);
    assert_eq!(undone, json!([{ "id": march_again, "undone": true }]));
    assert_eq!(nodes[0].stop().code(), Some(0));
    // B alone, knowing nothing of that: April with cheque 103, and cheque
    // 101 set back from March.
    nodes[1]
        .start("b-alone")
        .unwrap_or_else(|log| panic!("boot b alone: {log}"));
    set_cleared(&nodes[1], &[(&third, 1, true)]);
    let april = reconciled_as(&nodes[1], "Assets:Bank", "2026-04-30", "1013.00");
    set_cleared(&nodes[1], &[(&first, 1, false)]);
    for (index, label) in [(0, "a-again"), (2, "c-again")] {
        nodes[index]
            .start(label)
            .unwrap_or_else(|log| panic!("boot {label}: {log}"));
    }
    let ticked = ["Cheque 102", "Sales"];
    let on_all = alike_on(
        &nodes,
        books,
        &says(&["Cheque 103"], &ticked, &[false, true, true]),
    );
    assert_eq!(
        identifiers(&on_all, "reconciliations"),
        [april.clone(), march_again.clone(), march.clone()]
    );
    assert_eq!(
        identifiers(&on_all, "lastStatements"),
        std::slice::from_ref(&april)
    );
    // April stands on a beginning of nothing: its one line comes to -12.00,
    // and the statement ended at 1,013.00.
    let stands = &on_all["reconciling"];
    assert_eq!(stands["lastStatementDate"], "2026-04-30", "{on_all}");
    assert_eq!(number(&stands["lastEndingBalance"]), of("1013.00"));
    assert_eq!(number(&stands["beginningBalance"]), of("-12.00"));
    assert_eq!(number(&stands["beginningBalanceOff"]), of("-1025.00"));
    // March's report, undone, says the same of cheque 101 on every server.
    let report = |identifier: &str| {
        format!(
            "{{ reconciliation(id: \"{identifier}\") {{ reconciliation {{ undone changedSince
                {{ number }} }} changes {{ total rows {{ kind entryId line amount {{ number }}
                at }} }} }} }}"
        )
    };
    let set_back_once = |answer: &Value| {
        let changes = &answer["data"]["reconciliation"]["changes"];
        changes["total"] == 1 && changes["rows"][0]["kind"] == "SET_BACK"
    };
    let march_report = alike_on(&nodes, &report(&march_again), &set_back_once);
    let change = &march_report["reconciliation"]["changes"]["rows"][0];
    assert_eq!(change["entryId"], json!(first), "{march_report}");
    assert_eq!(number(&change["amount"]), of("900.00"), "{march_report}");
    assert!(change["at"].is_string(), "{march_report}");

    // C sets back cheque 103: April's report says so everywhere.
    set_cleared(&nodes[2], &[(&third, 1, false)]);
    alike_on(&nodes, books, &says(&[], &ticked, &[false, true, true]));
    let april_report = alike_on(&nodes, &report(&april), &set_back_once);
    let change = &april_report["reconciliation"]["changes"]["rows"][0];
    assert_eq!(change["entryId"], json!(third), "{april_report}");
    assert_eq!(number(&change["amount"]), of("12.00"), "{april_report}");

    // May finished on A, after the set-back, with cheque 103 again: every
    // line, and the beginning is right.
    set_cleared(&nodes[0], &[(&first, 1, true), (&third, 1, true)]);
    let every = ["Cheque 101", "Cheque 102", "Cheque 103", "Sales"];
    let may = reconciled_as(&nodes[0], "Assets:Bank", "2026-05-31", "1013.00");
    let on_all = alike_on(
        &nodes,
        books,
        &says(&every, &[], &[false, false, true, true]),
    );
    assert_eq!(
        identifiers(&on_all, "reconciliations"),
        [
            may.clone(),
            april.clone(),
            march_again.clone(),
            march.clone()
        ]
    );
    assert_eq!(
        identifiers(&on_all, "lastStatements"),
        std::slice::from_ref(&may)
    );
    let stands = &on_all["reconciling"];
    assert_eq!(number(&stands["beginningBalance"]), of("1013.00"));
    assert_eq!(number(&stands["beginningBalanceOff"]), of("0"));
    assert_eq!(
        on_all["verify"],
        json!({ "ok": true, "quarantined": [] }),
        "{on_all}"
    );

    // B after a restart has the same.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-restarted")
        .unwrap_or_else(|log| panic!("boot b again: {log}"));
    assert_eq!(acme(&nodes[1], books)["data"], on_all, "B after a restart");
    assert_eq!(
        acme(&nodes[1], &report(&april))["data"],
        april_report,
        "April's report on B after a restart"
    );
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// 022 unit 3: a server still on the previous release
/// (`GL_NODE_PREVIOUS_BINARY`) keeps undos and set-backs it doesn't read,
/// and passes them on. Of three servers B runs the previous release. A
/// finishes March while all three are up. With C stopped, A sets back one
/// of March's cheques, finishes April with another and undoes April; B's
/// file comes to hold the set-back and the undo, A stops, and C, started
/// with only B to hear from, has the cheque set back, April's cheque
/// ticked and no more, and April listed undone. B verifies its books
/// throughout, and reads the same once it runs this release. Skipped when
/// the variable is unset.
///
/// Bug-catch: an undo or a set-back the previous release refuses, drops or
/// doesn't serve to a peer: C never has April undone or cheque 102 set
/// back.
#[test]
fn the_previous_release_keeps_undos_and_set_backs_and_passes_them_on() {
    let Some(previous) = std::env::var_os(PREVIOUS_BINARY_VARIABLE)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!(
            "skipped: set {PREVIOUS_BINARY_VARIABLE} to the previous release's gl-node binary"
        );
        return;
    };
    assert!(
        previous.is_file(),
        "{PREVIOUS_BINARY_VARIABLE}: no binary at {}",
        previous.display()
    );
    let directories = three_directories();
    let binaries = [this_binary(), previous, this_binary()];
    let mut nodes = joined_in_acme(servers_of(&directories, binaries));
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let entered = |node: &Node, date: &str, narration: &str, number: &str| {
        let entry = json!({ "date": date, "narration": narration, "postings": [
            { "account": "Expenses:Rent", "amount": { "number": number, "currency": "USD" } },
            { "account": "Assets:Bank",
                "amount": { "number": format!("-{number}"), "currency": "USD" } } ] });
        let answer = acme_data(
            node,
            "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
            json!({ "input": entry }),
        );
        let entered = answer["appendTransaction"]["txid"].as_str();
        entered.expect("a txid").to_owned()
    };
    let lines = "{ journal { narration postings { cleared } }
        reconciliations(account: \"Assets:Bank\") { id undone } verify { ok } }";
    // What the previous release can answer: it has no `cleared` to give.
    let plain = "{ journal { narration } verify { ok } }";
    let holds = |entries: usize| {
        move |answer: &Value| {
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(entries) && answer["data"]["verify"]["ok"] == true
        }
    };
    // Every entry held, these reconciled and these ticked, and as many
    // reconciliations undone as `undone`.
    let says = |reconciled: &[&str], ticked: &[&str], undone: usize| {
        let owned = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        let (reconciled, ticked) = (owned(reconciled), owned(ticked));
        let holds = holds(3);
        move |answer: &Value| {
            let listed = answer["data"]["reconciliations"].as_array();
            let listed = listed.map(|listed| listed.iter());
            let listed = listed.into_iter().flatten();
            let undone_listed = listed.filter(|listed| listed["undone"] == true).count();
            holds(answer)
                && with_status(answer, "RECONCILED") == reconciled
                && with_status(answer, "CLEARED") == ticked
                && undone_listed == undone
        }
    };
    // B's file of the company's books, and how many of `record` it holds.
    let file = directories[1]
        .path()
        .canonicalize()
        .expect("canonical")
        .join("data/ledgers/acme/ledger.bean");
    let on_the_previous_release = |record: &str, wanted: usize| {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let held = text.matches(record).count();
            if held == wanted {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the previous release's file has {held} of {record}, not {wanted}"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    let undo_record = "event \"openledger-reconciliation-undone\"";
    let set_back_record = "\n  unreconciled: \"";

    // With all three up: March, of two cheques, finished on A.
    let first = entered(&nodes[0], "2026-03-05", "Cheque 101", "900.00");
    let second = entered(&nodes[0], "2026-03-12", "Cheque 102", "75.00");
    let third = entered(&nodes[0], "2026-04-05", "Cheque 103", "12.00");
    set_cleared(&nodes[0], &[(&first, 1, true), (&second, 1, true)]);
    let march = reconciled_as(&nodes[0], "Assets:Bank", "2026-03-31", "-975.00");
    let both = ["Cheque 101", "Cheque 102"];
    once(&nodes[2], lines, says(&both, &[], 0));
    once(&nodes[1], plain, holds(3));

    // C stopped: cheque 102 set back, and April finished and undone on A,
    // reach B alone. Then A stops, and C has only B to hear them from.
    assert_eq!(nodes[2].stop().code(), Some(0));
    set_cleared(&nodes[0], &[(&second, 1, false), (&third, 1, true)]);
    let april = reconciled_as(&nodes[0], "Assets:Bank", "2026-04-30", "-912.00");
    let undone = undo_reconciliation(&nodes[0], &april, &[&april]);
    assert_eq!(undone, json!([{ "id": april, "undone": true }]));
    on_the_previous_release(set_back_record, 1);
    on_the_previous_release(undo_record, 1);
    once(&nodes[1], plain, holds(3));
    assert_eq!(nodes[0].stop().code(), Some(0));
    nodes[2]
        .start("c-with-b-alone")
        .unwrap_or_else(|log| panic!("boot c with b alone: {log}"));
    let on_c = once(&nodes[2], lines, says(&["Cheque 101"], &["Cheque 103"], 1));
    let on_c = on_c["data"].clone();
    let listed: Vec<&Value> = on_c["reconciliations"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|listed| &listed["id"])
        .collect();
    assert_eq!(listed, [&json!(april), &json!(march)], "{on_c}");
    once(&nodes[1], plain, holds(3));

    // B on this release reads the undo and the set-back it kept.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1].binary = this_binary();
    nodes[1]
        .start("b-upgraded")
        .unwrap_or_else(|log| panic!("boot b on this release: {log}"));
    let on_b = once(&nodes[1], lines, says(&["Cheque 101"], &["Cheque 103"], 1));
    assert_eq!(on_b["data"], on_c);
    for node in nodes.iter_mut().skip(1) {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// An entry of ten dollars of rent, dated `date`, written on `node` to
/// company `acme`: the whole answer, refused or not.
fn rent_written(node: &Node, date: &str, narration: &str) -> Value {
    let entry = json!({ "date": date, "narration": narration, "postings": [
        { "account": "Expenses:Rent", "amount": { "number": "10.00", "currency": "USD" } },
        { "account": "Assets:Bank", "amount": { "number": "-10.00", "currency": "USD" } } ] });
    let body = json!({
        "query": "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }",
        "variables": { "input": entry },
    });
    let (status, text) = http(
        node.port,
        "/ledgers/acme/graphql",
        Some(&node.api_key),
        Some(&body.to_string()),
    )
    .expect("http");
    assert_eq!(status, 200, "{text}");
    serde_json::from_str::<Value>(&text).expect("JSON")
}

/// [`rent_written`], which must be taken: its txid.
fn rent_entered(node: &Node, date: &str, narration: &str) -> String {
    let answer = rent_written(node, date, narration);
    let entered = answer["data"]["appendTransaction"]["txid"].as_str();
    entered.unwrap_or_else(|| panic!("{answer}")).to_owned()
}

/// [`rent_written`] dated `date`, which `node` must refuse as dated in the
/// period closed through `closing`.
fn rent_refused(node: &Node, date: &str, closing: &str) {
    let answer = rent_written(node, date, "In a closed period");
    let refusal = &answer["errors"][0]["extensions"];
    assert_eq!(
        (&refusal["code"], &refusal["closingDate"]),
        (&json!("PERIOD_CLOSED"), &json!(closing)),
        "{answer}"
    );
}

/// `node` closes company `acme`'s books through `date`: the move.
fn books_closed(node: &Node, date: &str) -> Value {
    let closed = acme_data(
        node,
        "mutation($date: Date) { setClosingDate(date: $date) { closingDate previous at } }",
        json!({ "date": date }),
    );
    closed["setClosingDate"].clone()
}

/// The kind, date, narration and closing date of each change made in a
/// closed period that `answer` lists, sorted.
fn changes_listed(answer: &Value) -> Vec<(String, String, String, String)> {
    let rows = answer["data"]["closedPeriodExceptions"]["rows"].as_array();
    let rows = rows.map(|rows| rows.iter()).into_iter().flatten();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut listed: Vec<_> = rows
        .map(|row| {
            (
                text(&row["kind"]),
                text(&row["date"]),
                text(&row["narration"]),
                text(&row["closingDate"]),
            )
        })
        .collect();
    listed.sort();
    listed
}

/// 023 unit 3: the closing date, and what was changed in a closed period,
/// are the company's on every server, on the shipped binary. A chart, and
/// entries of October and November on B. With C stopped, A closes the
/// books through 2026-11-30: B has the date and refuses its own entry of
/// November with it. A and B stop, and C, which knows nothing of the close,
/// enters one of November 20 and edits the October entry. Together again,
/// every server has the date, C refuses its own November entry, and each
/// lists those two changes alike, with the date then. B moves the date back
/// to 2026-10-31, C enters one of November 25, and A closes November again:
/// every server has the three moves, the latest first, each with the date
/// before it, and still lists the two changes, not the entry of November
/// 25, written while November was open. Every server verifies, and B has
/// the same after a restart.
///
/// Bug-catch: CP-R41 (a peer's move of the closing date not taken into what
/// a server reads): B never has A's closing date.
#[test]
fn the_closing_date_is_the_companys_on_every_server() {
    let directories = three_directories();
    let mut nodes = three_servers_in_acme(&directories);
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let accounts = |answer: &Value| answer["data"]["accounts"].as_array().map(Vec::len) == Some(2);
    alike_on(&nodes, "{ accounts { name } }", &accounts);
    let books = "{ closingDate closingDateHistory { closingDate previous at }
        closedPeriodExceptions { total rows { kind entryId txid date narration closingDate at } }
        journal { narration } verify { ok quarantined } }";
    // Once a server has this closing date, lists this many changes and
    // holds this many entries.
    let says = |closing: Value, changes: usize, entries: usize| {
        move |answer: &Value| {
            let data = &answer["data"];
            data["closingDate"] == closing
                && data["closedPeriodExceptions"]["total"] == json!(changes)
                && data["journal"].as_array().map(Vec::len) == Some(entries)
        }
    };
    let october = rent_entered(&nodes[1], "2026-10-15", "October rent");
    rent_entered(&nodes[1], "2026-11-10", "November rent");
    alike_on(&nodes, books, &says(Value::Null, 0, 2));

    // C stopped: A closes November, and B holds its own writes to it.
    assert_eq!(nodes[2].stop().code(), Some(0));
    let closed = books_closed(&nodes[0], "2026-11-30");
    assert_eq!(closed["previous"], Value::Null, "{closed}");
    // C, which holds what A did, writes next: a second later, as in the
    // close's second their clocks could put C's writes before it.
    std::thread::sleep(Duration::from_millis(1_100));
    once(&nodes[1], books, says(json!("2026-11-30"), 0, 2));
    rent_refused(&nodes[1], "2026-11-15", "2026-11-30");

    // C alone, knowing nothing of the close: an entry of November and an
    // edit of October's.
    assert_eq!(nodes[0].stop().code(), Some(0));
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[2]
        .start("c-alone")
        .unwrap_or_else(|log| panic!("boot c alone: {log}"));
    once(&nodes[2], books, says(Value::Null, 0, 2));
    rent_entered(&nodes[2], "2026-11-20", "Written apart");
    let edited = json!({ "date": "2026-10-15", "narration": "October rent, edited", "postings": [
        { "account": "Expenses:Rent", "amount": { "number": "12.00", "currency": "USD" } },
        { "account": "Assets:Bank", "amount": { "number": "-12.00", "currency": "USD" } } ] });
    acme_data(
        &nodes[2],
        "mutation($txid: TxId!, $input: TransactionInput!) { editTransaction(txid: $txid, input: $input) { txid } }",
        json!({ "txid": october, "input": edited }),
    );
    for (index, label) in [(0, "a-again"), (1, "b-again")] {
        nodes[index]
            .start(label)
            .unwrap_or_else(|log| panic!("boot {label}: {log}"));
    }
    let on_all = alike_on(&nodes, books, &says(json!("2026-11-30"), 2, 3));
    let through = "2026-11-30".to_owned();
    let listed = vec![
        (
            "ADDED".to_owned(),
            "2026-11-20".to_owned(),
            "Written apart".to_owned(),
            through.clone(),
        ),
        (
            "EDITED".to_owned(),
            "2026-10-15".to_owned(),
            "October rent, edited".to_owned(),
            through.clone(),
        ),
    ];
    assert_eq!(
        changes_listed(&json!({ "data": on_all })),
        listed,
        "{on_all}"
    );
    rent_refused(&nodes[2], "2026-11-15", "2026-11-30");

    // November reopened on B, an entry of it on C, and closed again on A,
    // a second after that entry: what was written while it was open isn't
    // listed.
    let reopened = books_closed(&nodes[1], "2026-10-31");
    assert_eq!(reopened["previous"], "2026-11-30", "{reopened}");
    alike_on(&nodes, books, &says(json!("2026-10-31"), 2, 3));
    rent_entered(&nodes[2], "2026-11-25", "While November was open");
    alike_on(&nodes, books, &says(json!("2026-10-31"), 2, 4));
    std::thread::sleep(Duration::from_millis(1_100));
    books_closed(&nodes[0], "2026-11-30");
    let on_all = alike_on(&nodes, books, &says(json!("2026-11-30"), 2, 4));
    let moves: Vec<(&Value, &Value)> = on_all["closingDateHistory"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|change| (&change["closingDate"], &change["previous"]))
        .collect();
    assert_eq!(
        moves,
        [
            (&json!("2026-11-30"), &json!("2026-10-31")),
            (&json!("2026-10-31"), &json!("2026-11-30")),
            (&json!("2026-11-30"), &Value::Null),
        ],
        "{on_all}"
    );
    assert_eq!(
        changes_listed(&json!({ "data": on_all })),
        listed,
        "{on_all}"
    );
    assert_eq!(
        on_all["verify"],
        json!({ "ok": true, "quarantined": [] }),
        "{on_all}"
    );

    // B after a restart has the same.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1]
        .start("b-restarted")
        .unwrap_or_else(|log| panic!("boot b again: {log}"));
    assert_eq!(acme(&nodes[1], books)["data"], on_all, "B after a restart");
    rent_refused(&nodes[1], "2026-11-15", "2026-11-30");
    for node in nodes.iter_mut() {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// 023 unit 3: a server still on the previous release
/// (`GL_NODE_PREVIOUS_BINARY`) keeps the moves of the closing date it
/// doesn't read and passes them on, and what it writes in a period the
/// others hold closed is listed by them. Of three servers B runs the
/// previous release. A opens the chart, with its times, and enters one of
/// October. With C stopped, A closes the books through 2026-11-30; B's
/// file comes to hold the move, and B, which doesn't read it, enters one of
/// November 15, which A lists. A stops, and C, started with only B to hear
/// from, has the closing date, refuses its own entry of November with it,
/// and lists B's. B verifies its books throughout, and once on this
/// release has the same, and refuses its own. Skipped when the variable is
/// unset.
///
/// Bug-catch: a move of the closing date the previous release refuses,
/// drops or doesn't serve to a peer: C never has the closing date.
#[test]
fn the_previous_release_keeps_the_closing_date_and_passes_it_on() {
    let Some(previous) = std::env::var_os(PREVIOUS_BINARY_VARIABLE)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!(
            "skipped: set {PREVIOUS_BINARY_VARIABLE} to the previous release's gl-node binary"
        );
        return;
    };
    assert!(
        previous.is_file(),
        "{PREVIOUS_BINARY_VARIABLE}: no binary at {}",
        previous.display()
    );
    let directories = three_directories();
    let binaries = [this_binary(), previous, this_binary()];
    let mut nodes = joined_in_acme(servers_of(&directories, binaries));
    let chart: Vec<Value> = ["Assets:Bank", "Expenses:Rent"]
        .iter()
        .map(|name| json!({ "name": name, "date": "2026-01-01" }))
        .collect();
    acme_data(
        &nodes[0],
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }",
        json!({ "accounts": chart }),
    );
    let books = "{ closingDate closedPeriodExceptionCount
        closedPeriodExceptions { total rows { kind date narration closingDate } }
        journal { narration } verify { ok } }";
    // What the previous release can answer: it has no closing date to give.
    let plain = "{ journal { narration } verify { ok } }";
    let holds = |entries: usize| {
        move |answer: &Value| {
            let held = answer["data"]["journal"].as_array().map(Vec::len);
            held == Some(entries) && answer["data"]["verify"]["ok"] == true
        }
    };
    let says = |closing: Value, changes: usize, entries: usize| {
        let holds = holds(entries);
        move |answer: &Value| {
            let data = &answer["data"];
            holds(answer)
                && data["closingDate"] == closing
                && data["closedPeriodExceptionCount"] == json!(changes)
        }
    };
    rent_entered(&nodes[0], "2026-10-15", "October rent");
    once(&nodes[2], books, says(Value::Null, 0, 1));
    once(&nodes[1], plain, holds(1));

    // C stopped: A closes November, the move reaches B's file, and B, which
    // doesn't read it, enters one of November a second later.
    assert_eq!(nodes[2].stop().code(), Some(0));
    books_closed(&nodes[0], "2026-11-30");
    let file = directories[1]
        .path()
        .canonicalize()
        .expect("canonical")
        .join("data/ledgers/acme/ledger.bean");
    let deadline = Instant::now() + Duration::from_secs(90);
    while !std::fs::read_to_string(&file)
        .unwrap_or_default()
        .contains("event \"openledger-books-closed\"")
    {
        assert!(
            Instant::now() < deadline,
            "the previous release's file never held the move"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    std::thread::sleep(Duration::from_millis(1_100));
    rent_entered(&nodes[1], "2026-11-15", "Written on the previous release");
    once(&nodes[0], books, says(json!("2026-11-30"), 1, 2));
    let listed = vec![(
        "ADDED".to_owned(),
        "2026-11-15".to_owned(),
        "Written on the previous release".to_owned(),
        "2026-11-30".to_owned(),
    )];

    // A stopped: C has only B to hear from.
    assert_eq!(nodes[0].stop().code(), Some(0));
    nodes[2]
        .start("c-with-b-alone")
        .unwrap_or_else(|log| panic!("boot c with b alone: {log}"));
    let on_c = once(&nodes[2], books, says(json!("2026-11-30"), 1, 2));
    assert_eq!(changes_listed(&on_c), listed, "{on_c}");
    rent_refused(&nodes[2], "2026-11-16", "2026-11-30");
    once(&nodes[1], plain, holds(2));

    // B on this release reads the move it kept.
    assert_eq!(nodes[1].stop().code(), Some(0));
    nodes[1].binary = this_binary();
    nodes[1]
        .start("b-upgraded")
        .unwrap_or_else(|log| panic!("boot b on this release: {log}"));
    let on_b = once(&nodes[1], books, says(json!("2026-11-30"), 1, 2));
    assert_eq!(on_b["data"], on_c["data"]);
    rent_refused(&nodes[1], "2026-11-16", "2026-11-30");
    for node in nodes.iter_mut().skip(1) {
        assert_eq!(node.stop().code(), Some(0));
    }
}

/// The upgrade and rollback procedure of docs/OPERATIONS.md, from the previous
/// release's binary (`GL_NODE_PREVIOUS_BINARY`) to this one: the previous
/// version writes a ledger and a backup is taken; this version starts on those
/// files with the balance unchanged, writes, edits the entry made before the
/// upgrade and deletes the one made after (014), restores that one, voids it
/// by a batch, and undoes the batch and then that undo (016), imports a file
/// and books a row of a bank statement (017), matches another of its rows to
/// an entry typed before (018), marks a line of another as cleared (019),
/// reconciles the account (020), undoes that, reconciles it again and sets
/// one of its lines back (022), closes the books (023), and starts a
/// company over (015); the previous version, started on those files as
/// they are, keeps the move of the closing date, writes an entry in the
/// period closed, keeps the
/// balance, shows the corrections as this one does, takes the matched entry
/// for one from the bank, keeps the records of marks, reconciliations and
/// undos it doesn't know, and serves the company on its new books, and this
/// version then finds its review list, its statements' rows, its match, its
/// marks, its reconciliations with the undo, and the set-back as it left
/// them, and its closing date, with that entry listed as made in the
/// closed period; the previous version starts on the restored backup with the
/// pre-upgrade balance; and this version upgrades from there again. Skipped
/// when the variable is unset — `release.sh --previous` sets it.
///
/// Bug-catch: a release that cannot read the previous release's files, or
/// writes files a restored backup does not undo, or a correction the previous
/// release cannot read, or a started-over company it cannot serve (going back
/// without the backup), fails here before it ships.
#[test]
fn an_upgrade_from_the_previous_release_and_a_rollback_keep_the_books() {
    // Unset or empty (`release.sh` without `--previous`) means skip.
    let Some(previous) = std::env::var_os(PREVIOUS_BINARY_VARIABLE)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!(
            "skipped: set {PREVIOUS_BINARY_VARIABLE} to the previous release's gl-node binary"
        );
        return;
    };
    assert!(
        previous.is_file(),
        "{PREVIOUS_BINARY_VARIABLE}: no binary at {}",
        previous.display()
    );
    let current = this_binary();
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let backup = directory.join("backup");
    let ledger_files = ["ledger.bean", "ledger.bean.journal"];
    let mut node = Node::new(previous.clone(), &directory);

    // 1. The previous release writes a ledger; a backup is taken while stopped.
    node.start("previous")
        .unwrap_or_else(|log| panic!("previous release boot: {log}"));
    node.mutate(
        r#"mutation { a1: openAccount(name: "Assets:Cash", date: "2024-01-01", currencies: ["USD"])
            a2: openAccount(name: "Income:Salary", date: "2024-01-01") }"#,
    );
    let before_upgrade = post(&node, "2024-02-01", "Before the upgrade", "1000")["data"]
        ["appendTransaction"]["txid"]
        .as_str()
        .expect("txid")
        .to_owned();
    assert_eq!(node.cash(), usd("1000"));
    // 021: a statement's row with the bank's id, taken by the previous
    // release, whose file keeps the id and not what the row said.
    let taken = node.mutate(
        r#"mutation { uploadBankStatement(ledgerAccount: "Assets:Cash", name: "feb.qfx", rows: [
            { date: "2024-02-10", amount: "-20.00", currency: "USD", description: "CARD",
              bankId: "202402100" }]) { id added } }"#,
    );
    let taken = &taken["data"]["uploadBankStatement"];
    assert_eq!(taken["added"], 1, "{taken}");
    let by_the_previous_release = taken["id"].clone();
    assert_eq!(node.stop().code(), Some(0));
    std::fs::create_dir(&backup).expect("backup dir");
    for name in ledger_files {
        if directory.join(name).exists() {
            std::fs::copy(directory.join(name), backup.join(name)).expect("back up");
        }
    }

    // 2. Upgrade: this release starts on those files, keeps them, and writes.
    node.binary = current.clone();
    node.start("upgraded")
        .unwrap_or_else(|log| panic!("upgraded boot: {log}"));
    assert_eq!(node.cash(), usd("1000"), "the upgrade keeps the balance");
    node.assert_verified("after the upgrade");
    // 021: the bank lists that day anew, a payment more at its head, so the
    // id the previous release took names another payment. Both rows are
    // taken: the one with the known id is marked with the row it met, read
    // from the previous release's file, and the card payment under its
    // new id with the row alike. Sent again, the file adds nothing.
    let relisted = r#"mutation { uploadBankStatement(ledgerAccount: "Assets:Cash", name: "feb.qfx",
        rows: [{ date: "2024-02-10", amount: "-25.00", currency: "USD", description: "SHOP",
                 bankId: "202402100" },
               { date: "2024-02-10", amount: "-20.00", currency: "USD", description: "CARD",
                 bankId: "202402101" }]) { id added skipped } }"#;
    let first = node.mutate(relisted)["data"]["uploadBankStatement"].clone();
    assert_eq!((&first["added"], &first["skipped"]), (&json!(2), &json!(0)));
    let again = node.mutate(relisted)["data"]["uploadBankStatement"].clone();
    assert_eq!((&again["added"], &again["skipped"]), (&json!(0), &json!(2)));
    let of_cash = node.graphql(
        r#"{ bankInbox(ledgerAccount: "Assets:Cash") { transactions { transactionId uploadId
            description possibleDuplicate { txid transactionId } } } }"#,
    );
    let rows = of_cash["data"]["bankInbox"]["transactions"].as_array();
    let rows = rows.unwrap_or_else(|| panic!("{of_cash}"));
    assert_eq!(rows.len(), 3, "{of_cash}");
    let old = |row: &&Value| row["uploadId"] == by_the_previous_release;
    let old_row = rows.iter().find(old).expect("the previous release's row");
    let met = json!({ "txid": null, "transactionId": old_row["transactionId"] });
    for row in rows.iter().filter(|row| !old(row)) {
        assert_eq!(row["possibleDuplicate"], met, "{of_cash}");
    }
    assert!(old_row["possibleDuplicate"]["transactionId"].is_string());
    // Put away, so that what follows finds the inbox as it was.
    for row in rows {
        let ignored = node.mutate(&format!(
            r#"mutation {{ ignoreBankTransactions(items: [{{ transactionId: {} }}]) {{ ok }} }}"#,
            row["transactionId"]
        ));
        assert_eq!(ignored["data"]["ignoreBankTransactions"][0]["ok"], true);
    }
    for upload in [&by_the_previous_release, &first["id"], &again["id"]] {
        node.mutate(&format!(
            "mutation {{ removeStatementUpload(id: {upload}) }}"
        ));
    }
    let tidy = node.graphql("{ bankInbox { total } statementUploads { id } }");
    let empty = json!({ "bankInbox": { "total": 0 }, "statementUploads": [] });
    assert_eq!(tidy["data"], empty, "{tidy}");
    let after_upgrade = post(&node, "2024-03-01", "After the upgrade", "500")["data"]
        ["appendTransaction"]["txid"]
        .as_str()
        .expect("txid")
        .to_owned();
    assert_eq!(node.cash(), usd("1500"));
    // 011 unit 26: sending the previous release's entry again, at another
    // time, is still no second entry; each entry has the time it was
    // entered (the previous release, 0.11.0, writes one too).
    let again = post(&node, "2024-02-01", "Before the upgrade", "1000");
    assert_eq!(
        again["data"]["appendTransaction"]["txid"], before_upgrade,
        "{again}"
    );
    assert_eq!(node.cash(), usd("1500"));
    let times = node.graphql("{ journal { enteredAt } }");
    let times = &times["data"]["journal"];
    assert!(
        times[0]["enteredAt"].is_string() && times[1]["enteredAt"].is_string(),
        "{times}"
    );
    // A correction of each: the entry from before the upgrade edited, the one
    // from after it deleted.
    node.mutate(&format!(
        r#"mutation {{ editTransaction(txid: "{before_upgrade}", input: {{ date: "2024-02-01",
            narration: "Before the upgrade, edited", postings: [
            {{ account: "Assets:Cash", amount: {{ number: "900", currency: "USD" }} }},
            {{ account: "Income:Salary" }}] }}) {{ txid }} }}"#
    ));
    let deleted = node.mutate(&format!(
        r#"mutation {{ deleteTransactions(items: [{{ txid: "{after_upgrade}" }}]) {{ ok code }} }}"#
    ));
    assert_eq!(
        deleted["data"]["deleteTransactions"],
        json!([{ "ok": true, "code": null }]),
        "the delete after the upgrade"
    );
    assert_eq!(node.cash(), usd("900"), "the corrections after the upgrade");
    node.assert_verified("after the corrections");
    // 016: the deleted entry restored, voided by a batch, the batch undone,
    // and that undo undone: it ends voided, in the journal at zero.
    let restored = node.mutate(&format!(
        r#"mutation {{ restoreTransactions(txids: ["{after_upgrade}"]) {{ ok currentTxid }} }}"#
    ));
    let restored = restored["data"]["restoreTransactions"][0]["currentTxid"]
        .as_str()
        .unwrap_or_else(|| panic!("the restore after the upgrade: {restored}"))
        .to_owned();
    assert_eq!(node.cash(), usd("1400"), "the restore after the upgrade");
    let voided = node.mutate(&format!(
        r#"mutation {{ changeTransactions(changes: [{{ void: "{restored}" }}]) {{ batch {{ id }} }} }}"#
    ));
    let voided = voided["data"]["changeTransactions"]["batch"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the batch after the upgrade: {voided}"))
        .to_owned();
    assert_eq!(node.cash(), usd("900"), "the void after the upgrade");
    let undo = |batch: &str| {
        let undone = node.mutate(&format!(
            r#"mutation {{ undoBatch(batchId: "{batch}") {{ batch {{ id }} refused {{ code }} }} }}"#
        ));
        let made = undone["data"]["undoBatch"]["batch"]["id"].as_str();
        made.unwrap_or_else(|| panic!("the undo of {batch}: {undone}"))
            .to_owned()
    };
    let undone = undo(&voided);
    assert_eq!(node.cash(), usd("1400"), "the undo after the upgrade");
    undo(&undone);
    assert_eq!(node.cash(), usd("900"), "the undo undone");
    node.assert_verified("after the void, the batch and its undos");
    // 017: a file imported and approved, a statement uploaded and a row of
    // it booked.
    node.mutate(
        r#"mutation { a1: openAccount(name: "Assets:Bank", date: "2024-01-01")
            a2: openAccount(name: "Expenses:Rent", date: "2024-01-01") }"#,
    );
    let import = node.mutate(r#"mutation { beginImport(name: "old.bean", source: "bean") }"#);
    let import = import["data"]["beginImport"]
        .as_str()
        .expect("an import")
        .to_owned();
    node.mutate(&format!(
        r#"mutation {{ addToImport(id: "{import}", part: 1,
            text: "2024-04-01 * \"Imported\"\n  Expenses:Rent  40 USD\n  Assets:Bank\n") }}"#
    ));
    let approved = node.mutate(&format!(
        r#"mutation {{ finishImport(id: "{import}") {{ refusedTotal }}
            approveImport(id: "{import}") {{ entered }} }}"#
    ));
    let entered = json!({ "finishImport": { "refusedTotal": 0 },
        "approveImport": { "entered": 1 } });
    assert_eq!(approved["data"], entered, "the import after the upgrade");
    let uploaded = node.mutate(
        r#"mutation { uploadBankStatement(ledgerAccount: "Assets:Bank", name: "april.csv", rows: [
            { date: "2024-04-02", amount: "-900.00", currency: "USD", description: "RENT" },
            { date: "2024-04-03", amount: "-4.50", currency: "USD", description: "COFFEE" },
            { date: "2024-04-05", amount: "-60.00", currency: "USD", description: "CHECK 7" }])
            { added } }"#,
    );
    assert_eq!(uploaded["data"]["uploadBankStatement"]["added"], 3);
    // 018: a cheque typed days before the bank shows it, and its row matched
    // to it, as Pending suggests.
    let typed = node.mutate(
        r#"mutation { appendTransaction(input: { date: "2024-03-30", narration: "Cheque 7",
            postings: [{ account: "Expenses:Rent", amount: { number: "60.00", currency: "USD" } },
            { account: "Assets:Bank", amount: { number: "-60.00", currency: "USD" } }] })
            { txid } }"#,
    );
    let typed = typed["data"]["appendTransaction"]["txid"].clone();
    let suggested = node.graphql(
        "{ bankInbox(suggested: true) { transactions { transactionId
            suggestedMatches { txid } } } }",
    );
    let cheque = &suggested["data"]["bankInbox"]["transactions"][0];
    assert_eq!(cheque["suggestedMatches"][0]["txid"], typed, "{suggested}");
    let cheque = cheque["transactionId"].as_str().expect("a row");
    let typed = typed.as_str().expect("a txid");
    let matched = node.mutate(&format!(
        r#"mutation {{ matchBankTransactions(items: [{{ transactionId: "{cheque}",
            txid: "{typed}" }}]) {{ ok txid }} }}"#
    ));
    let matched = &matched["data"]["matchBankTransactions"][0];
    assert_eq!(matched["ok"], true, "{matched}");
    let matched = matched["txid"].as_str().expect("a txid").to_owned();
    let waiting = node.graphql("{ bankInbox { transactions { transactionId } } }");
    let rent = waiting["data"]["bankInbox"]["transactions"][0]["transactionId"]
        .as_str()
        .unwrap_or_else(|| panic!("the statement's rows: {waiting}"))
        .to_owned();
    let booked = node.mutate(&format!(
        r#"mutation {{ classifyBankTransactions(items: [{{ transactionId: "{rent}",
            account: "Expenses:Rent" }}]) {{ ok }} }}"#
    ));
    assert_eq!(
        booked["data"]["classifyBankTransactions"][0]["ok"], true,
        "{booked}"
    );
    // 019: a cheque the bank hasn't shown as a row, ticked as cleared. The
    // mark is a record of its own, which the previous release doesn't know.
    let ticked = node.mutate(
        r#"mutation { appendTransaction(input: { date: "2024-03-31", narration: "Cheque 8",
            postings: [{ account: "Expenses:Rent", amount: { number: "25.00", currency: "USD" } },
            { account: "Assets:Bank", amount: { number: "-25.00", currency: "USD" } }] })
            { txid } }"#,
    );
    let ticked = ticked["data"]["appendTransaction"]["txid"].clone();
    let ticked = ticked.as_str().expect("a txid").to_owned();
    let marked = node.mutate(&format!(
        r#"mutation {{ setCleared(lines: [{{ txid: "{ticked}", line: 1, cleared: true }}])
            {{ ok cleared }} }}"#
    ));
    let done = json!({ "ok": true, "cleared": "CLEARED" });
    assert_eq!(marked["data"]["setCleared"][0], done, "{marked}");
    // 022: another cheque ticked, to be set back once reconciled.
    let set_back = node.mutate(
        r#"mutation { appendTransaction(input: { date: "2024-03-31", narration: "Cheque 9",
            postings: [{ account: "Expenses:Rent", amount: { number: "15.00", currency: "USD" } },
            { account: "Assets:Bank", amount: { number: "-15.00", currency: "USD" } }] })
            { txid } }"#,
    );
    let set_back = set_back["data"]["appendTransaction"]["txid"].clone();
    let set_back = set_back.as_str().expect("a txid").to_owned();
    let marked = node.mutate(&format!(
        r#"mutation {{ setCleared(lines: [{{ txid: "{set_back}", line: 1, cleared: true }}])
            {{ ok cleared }} }}"#
    ));
    assert_eq!(marked["data"]["setCleared"][0], done, "{marked}");
    // 020: the bank account reconciled to a statement of that day, of what
    // its cleared lines come to, which the first call says. A
    // reconciliation is a record of its own too.
    let reconcile = |ending: &str| {
        node.graphql(&format!(
            r#"mutation {{ reconcileAccount(account: "Assets:Bank", statementDate: "2024-03-31",
                endingBalance: "{ending}") {{ lines id }} }}"#
        ))
    };
    let off = reconcile("0");
    let refusal = &off["errors"][0]["extensions"];
    assert_eq!(refusal["code"], "DIFFERENCE_NOT_ZERO", "{off}");
    let difference = refusal["difference"].as_str().expect("a difference");
    let ending = match difference.strip_prefix('-') {
        Some(ending) => ending.to_owned(),
        None => format!("-{difference}"),
    };
    let reconciled = reconcile(&ending);
    let lines = reconciled["data"]["reconcileAccount"]["lines"].as_u64();
    assert!(lines.is_some_and(|lines| lines > 0), "{reconciled}");
    // 022: that reconciliation undone, in a record of its own, and finished
    // again; then Cheque 9 set back from it, in a record of marks.
    let first = reconciled["data"]["reconcileAccount"]["id"].clone();
    let first = first.as_str().expect("an id").to_owned();
    let undone = node.mutate(&format!(
        r#"mutation {{ undoReconciliation(id: "{first}", expected: ["{first}"]) {{ undone }} }}"#
    ));
    let answer = &undone["data"]["undoReconciliation"];
    assert_eq!(answer, &json!([{ "undone": true }]), "{undone}");
    let again = reconcile(&ending);
    let again_lines = again["data"]["reconcileAccount"]["lines"].as_u64();
    assert_eq!(again_lines, lines, "{again}");
    let again = again["data"]["reconcileAccount"]["id"].clone();
    let again = again.as_str().expect("an id").to_owned();
    let unmarked = node.mutate(&format!(
        r#"mutation {{ setCleared(lines: [{{ txid: "{set_back}", line: 1, cleared: false }}])
            {{ ok cleared }} }}"#
    ));
    let back = json!({ "ok": true, "cleared": "NOT_CLEARED" });
    assert_eq!(unmarked["data"]["setCleared"][0], back, "{unmarked}");
    let beside_the_books = format!(
        r#"{{ stagedImports {{ waiting approved }} bankInbox {{ total }}
        statementUploads {{ name }} journalPage(fromBank: true) {{ total }}
        transaction(txid: "{matched}") {{ date current
            postings {{ account bankLine metadata {{ key }} }} }}
        ticked: transaction(txid: "{ticked}") {{ current postings {{ cleared }} }}
        setBack: transaction(txid: "{set_back}") {{ current postings {{ cleared }} }}
        reconciliations(account: "Assets:Bank") {{ id undone }}
        lastStatements {{ id statementDate }}
        reconciliation(id: "{again}") {{ changes {{ total rows {{ kind entryId }} }} }} }}"#
    );
    let beside_the_books = beside_the_books.as_str();
    let as_left = node.graphql(beside_the_books)["data"].clone();
    let keys = json!([{ "key": "bank-date" }, { "key": "bank-description" },
        { "key": "bank-row" }]);
    let both = json!({ "stagedImports": [{ "waiting": 0, "approved": 1 }],
        "bankInbox": { "total": 1 }, "statementUploads": [{ "name": "april.csv" }],
        "journalPage": { "total": 2 },
        "transaction": { "date": "2024-03-30", "current": true, "postings": [
            { "account": "Expenses:Rent", "bankLine": false, "metadata": [] },
            { "account": "Assets:Bank", "bankLine": true, "metadata": keys }] },
        "ticked": { "current": true, "postings": [
            { "cleared": "NOT_CLEARED" }, { "cleared": "RECONCILED" }] },
        "setBack": { "current": true, "postings": [
            { "cleared": "NOT_CLEARED" }, { "cleared": "NOT_CLEARED" }] },
        "reconciliations": [{ "id": again, "undone": false }, { "id": first, "undone": true }],
        "lastStatements": [{ "id": again, "statementDate": "2024-03-31" }],
        "reconciliation": { "changes": { "total": 1,
            "rows": [{ "kind": "SET_BACK", "entryId": set_back }] } } });
    assert_eq!(
        as_left, both,
        "the import, the statement, the match, the marks, the reconciliations and the set-back"
    );
    let of_the_bank = r#"{ account(name: "Assets:Bank") { balances { number currency } } }"#;
    let bank_as_left = node.graphql(of_the_bank)["data"].clone();
    assert!(bank_as_left["account"]["balances"][0]["number"].is_string());
    node.assert_verified("after the import, the statement and the match");
    // 023: the books closed through March 2024, an entry of March refused.
    // The move is a record of its own, which the previous release doesn't
    // know.
    let closed =
        node.mutate(r#"mutation { setClosingDate(date: "2024-03-31") { closingDate previous } }"#);
    let move_made = json!({ "closingDate": "2024-03-31", "previous": null });
    assert_eq!(closed["data"]["setClosingDate"], move_made, "{closed}");
    let refused = node.graphql(
        r#"mutation { appendTransaction(input: { date: "2024-03-15", narration: "In March",
            postings: [{ account: "Assets:Cash", amount: { number: "5", currency: "USD" } },
            { account: "Income:Salary" }] }) { txid } }"#,
    );
    let refusal = &refused["errors"][0]["extensions"];
    assert_eq!(refusal["code"], "PERIOD_CLOSED", "{refused}");
    assert_eq!(refusal["closingDate"], "2024-03-31", "{refused}");
    let closing = "{ closingDate closingDateHistory { closingDate previous }
        closedPeriodExceptions { total rows { kind date narration closingDate } } }";
    let none = json!({ "closingDate": "2024-03-31", "closingDateHistory": [move_made],
        "closedPeriodExceptions": { "total": 0, "rows": [] } });
    assert_eq!(node.graphql(closing)["data"], none, "the books closed");
    // A company added and started over (015), with an entry in each books.
    let run = |node: &Node, arguments: &[&str]| run_gl_node(node, arguments, None);
    let in_acme = |node: &Node, narration: &str| {
        let written = acme(
            node,
            &format!(
                r#"mutation {{ appendTransaction(input: {{ date: "2026-02-01", narration: "{narration}", postings: [
                    {{ account: "Assets:Bank", amount: {{ number: "10", currency: "USD" }} }},
                    {{ account: "Income:Sales" }}] }}) {{ txid }} }}"#
            ),
        );
        assert!(written.get("errors").is_none(), "{written}");
    };
    let port = free_datagram_ports(1)[0];
    run(
        &node,
        &["ledger", "add", "acme", "--new-mesh", &port_range(port)],
    );
    let added = run(
        &node,
        &[
            "user", "--ledger", "acme", "add", "--name", "Ana", "--role", "read",
        ],
    );
    let ana = line_with(&added, "key:")
        .trim_start_matches("key:")
        .trim()
        .to_owned();
    let opened = acme(
        &node,
        r#"mutation { a1: openAccount(name: "Assets:Bank", date: "2026-01-01")
            a2: openAccount(name: "Income:Sales", date: "2026-01-01") }"#,
    );
    assert!(opened.get("errors").is_none(), "{opened}");
    in_acme(&node, "in the old books");
    run(
        &node,
        &[
            "ledger",
            "start-over",
            "acme",
            "--keep",
            "keep-accounts",
            "--confirm",
            "acme",
        ],
    );
    in_acme(&node, "in the new books");
    assert_eq!(node.stop().code(), Some(0));

    // 2b. Going back without the backup: the previous release reads the
    //     corrections' files as this one does, and serves the company on its
    //     new books, to a person's key too, the archive left where it is.
    node.binary = previous.clone();
    node.start("previous-on-this-releases-files")
        .unwrap_or_else(|log| panic!("previous release on this one's files: {log}"));
    let journal = acme_as(&node, &ana, "{ journal { narration } verify { ok } }");
    assert_eq!(
        journal["data"],
        json!({ "journal": [{ "narration": "in the new books" }], "verify": { "ok": true } }),
        "{journal}"
    );
    assert_eq!(
        node.cash(),
        usd("900"),
        "the previous release keeps the balance"
    );
    node.assert_verified("the previous release on the corrections");
    let journal = node.graphql("{ journal { narration } }");
    assert_eq!(
        journal["data"]["journal"].as_array().map(Vec::len),
        Some(7),
        "one entry, edited; another voided, at zero; the imported one, the statement's, the matched one and the two ticked: {journal}"
    );
    // 018: the previous release reads the matched entry, and takes it for
    // one from the bank (OPERATIONS, *To 0.12.0*): the books are the same.
    let from_the_bank = node.graphql(&format!(
        r#"{{ journalPage(fromBank: true) {{ total }}
        transaction(txid: "{matched}") {{ date current links }} }}"#
    ));
    let link = format!("bankfile-{cheque}");
    let read = json!({ "journalPage": { "total": 2 },
        "transaction": { "date": "2024-03-30", "current": true, "links": [link] } });
    assert_eq!(from_the_bank["data"], read, "{from_the_bank}");
    assert_eq!(
        node.graphql(of_the_bank)["data"],
        bank_as_left,
        "the previous release keeps the bank account's balance"
    );
    // 021: it reads the statements' file this release wrote, whose rows
    // carry what they said, which it has no use for.
    let statements = node.graphql("{ bankInbox { total } statementUploads { name } }");
    let read = json!({ "bankInbox": { "total": 1 },
        "statementUploads": [{ "name": "april.csv" }] });
    assert_eq!(statements["data"], read, "{statements}");
    // 019, 020, 022: it started on books with records of cleared marks, of
    // reconciliations and of an undo, which it doesn't read, verified them
    // above, and has the ticked entry as it is.
    let unread = node.graphql(&format!(
        r#"{{ transaction(txid: "{ticked}") {{ current narration }} }}"#
    ));
    let kept = json!({ "transaction": { "current": true, "narration": "Cheque 8" } });
    assert_eq!(unread["data"], kept, "{unread}");
    // 023: it doesn't read the closing date, and takes an entry of March,
    // which this release lists as a change made in a closed period.
    post(&node, "2024-03-20", "Written by the previous release", "7");
    assert_eq!(node.stop().code(), Some(0));
    let file = std::fs::read_to_string(directory.join("ledger.bean")).expect("the ledger file");
    assert!(
        file.contains(r#"event "openledger-cleared""#),
        "the previous release kept the record of marks in the file"
    );
    assert!(
        file.contains(r#"event "openledger-reconciled""#),
        "the previous release kept the reconciliation in the file"
    );
    assert!(
        file.contains(r#"event "openledger-reconciliation-undone""#),
        "the previous release kept the undo in the file"
    );
    assert!(
        file.contains("\n  unreconciled: \""),
        "the previous release kept the set-back in the file"
    );
    assert!(
        file.contains(r#"event "openledger-books-closed""#),
        "the previous release kept the move of the closing date in the file"
    );
    // 2c. And forward again (017): the previous release left the review list
    //     and the statements' rows alone, and this one has them as it left
    //     them.
    node.binary = current.clone();
    node.start("this-release-again")
        .unwrap_or_else(|log| panic!("this release again: {log}"));
    assert_eq!(
        node.graphql(beside_the_books)["data"],
        as_left,
        "the review list, the statements' rows, the match, the marks, the reconciliations and the set-back after the previous release ran"
    );
    let listed = json!({ "closingDate": "2024-03-31", "closingDateHistory": [move_made],
        "closedPeriodExceptions": { "total": 1, "rows": [{ "kind": "ADDED",
            "date": "2024-03-20", "narration": "Written by the previous release",
            "closingDate": "2024-03-31" }] } });
    assert_eq!(
        node.graphql(closing)["data"],
        listed,
        "the closing date kept, and the previous release's entry of March listed"
    );
    // 021: the statement sent again over the rows both releases have had in
    // their file, booked, matched and waiting: every row is known.
    let again = node.mutate(
        r#"mutation { uploadBankStatement(ledgerAccount: "Assets:Bank", name: "april.csv", rows: [
            { date: "2024-04-02", amount: "-900.00", currency: "USD", description: "RENT" },
            { date: "2024-04-03", amount: "-4.50", currency: "USD", description: "COFFEE" },
            { date: "2024-04-05", amount: "-60.00", currency: "USD", description: "CHECK 7" }])
            { added skipped } }"#,
    );
    let known = json!({ "added": 0, "skipped": 3 });
    assert_eq!(again["data"]["uploadBankStatement"], known, "{again}");
    assert_eq!(node.stop().code(), Some(0));
    let archives: Vec<_> = std::fs::read_dir(directory.join("data/ledgers/acme/archives"))
        .expect("the archives")
        .collect();
    assert_eq!(archives.len(), 1, "{archives:?}");

    // 3. Rollback: the previous release on the restored backup — the ledger
    //    files deleted first, as the procedure says.
    for name in ledger_files {
        let _ = std::fs::remove_file(directory.join(name));
        if backup.join(name).exists() {
            std::fs::copy(backup.join(name), directory.join(name)).expect("restore");
        }
    }
    node.binary = previous;
    node.start("rolled-back")
        .unwrap_or_else(|log| panic!("rollback boot: {log}"));
    assert_eq!(
        node.cash(),
        usd("1000"),
        "the rollback restores the pre-upgrade balance"
    );
    node.assert_verified("after the rollback");
    assert_eq!(node.stop().code(), Some(0));

    // 4. Upgrade again from the restored state.
    node.binary = current;
    node.start("upgraded-again")
        .unwrap_or_else(|log| panic!("second upgrade boot: {log}"));
    assert_eq!(node.cash(), usd("1000"));
    // 017: the review list and the statements' rows aren't the ledger's
    // files, and stayed. On the restored books the import's entry waits
    // again, and the row that still waited does.
    let stayed = node.graphql("{ stagedImports { waiting approved } bankInbox { total } }");
    let waits = json!({ "stagedImports": [{ "waiting": 1, "approved": 0 }],
        "bankInbox": { "total": 1 } });
    assert_eq!(stayed["data"], waits, "{stayed}");
    assert_eq!(node.stop().code(), Some(0));
}

/// 011 unit 18 (the UI's gap 18), as the UI saw it: while one company's long
/// read runs — a year's journal of 10,000 entries — a small request to
/// another company is answered at once, not when the read ends. Before, the
/// read held an async worker and the small request's connection waited
/// behind it (689 ms beside an 800 ms journal, on a debug build).
///
/// Bug-catch: WU-R147 (a company's request run on the async worker).
#[test]
fn a_long_read_does_not_hold_up_another_companys_request() {
    let directory = tempfile::tempdir().expect("tempdir");
    let directory = directory.path().canonicalize().expect("canonical tempdir");
    let mut node = Node::new(this_binary(), &directory);
    let mut books =
        String::from("2020-01-01 open Assets:Cash USD\n2020-01-01 open Income:Salary USD\n\n");
    for index in 0..10_000 {
        let day = index % 336;
        books.push_str(&format!(
            "2025-{:02}-{:02} * \"Entry {index}\"\n  Assets:Cash  10.00 USD\n  Income:Salary  -10.00 USD\n\n",
            day / 28 + 1,
            day % 28 + 1
        ));
    }
    std::fs::write(directory.join("ledger.bean"), books).expect("the default company's books");
    let acme = directory.join("data/ledgers/acme");
    std::fs::create_dir_all(&acme).expect("acme folder");
    std::fs::write(
        acme.join("ledger.json"),
        json!({
            "signing": { "enabled": true },
            "p2p": {
                "enabled": true,
                "relayMode": "disabled",
                "bootstrapEndpointIds": [],
                "swarmTopic": format!("shipped-binary/acme-{}", random_hexadecimal(8)),
                "meshId": format!("acme-{}", random_hexadecimal(16)),
            },
        })
        .to_string(),
    )
    .expect("acme ledger.json");
    node.start("long-read").expect("boot");

    let long_read = json!({ "query": "{ journal(from: \"2025-01-01\", to: \"2025-12-31\", limit: 10000) { txid date narration postings { account amount { number currency } } } }" }).to_string();
    let small = json!({ "query": "{ __typename }" }).to_string();
    let port = node.port;
    let started = Instant::now();
    let reading = {
        let key = node.api_key.clone();
        std::thread::spawn(move || {
            let answer = http(port, "/graphql", Some(&key), Some(&long_read));
            (answer, started.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(50));
    let sent = Instant::now();
    let answer = http(
        port,
        "/ledgers/acme/graphql",
        Some(&node.api_key),
        Some(&small),
    );
    let small_took = sent.elapsed();
    let (read, read_answered) = reading.join().expect("the long read");

    let (status, body) = read.expect("the long read answered");
    assert_eq!(status, 200);
    let entries: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(
        entries["data"]["journal"].as_array().map(Vec::len),
        Some(10_000),
        "the whole year"
    );
    assert_eq!(
        answer.expect("the small request answered"),
        (200, r#"{"data":{"__typename":"QueryRoot"}}"#.to_owned())
    );
    // Before: the small request took nearly all the read's time (689 ms of
    // 800); now a few milliseconds. A quarter leaves room for a loaded machine.
    assert!(
        small_took * 4 < read_answered,
        "the small request took {small_took:?}, waiting on the long read ({read_answered:?})"
    );
}
