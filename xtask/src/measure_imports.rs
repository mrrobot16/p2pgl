//! Measure a large import and a large bank statement inbox on a gl-node
//! (`docs/build-log/017-imports`, unit 6), and Pending's suggested matches
//! on large books (`docs/build-log/018-match-bank-transactions`, unit 5),
//! cleared marks and the register's filter by them
//! (`docs/build-log/019-cleared-marks`, unit 3), and reconciling a statement
//! of the lines marked (`docs/build-log/020-reconcile-an-account`, unit 3),
//! and undoing it and the account's history
//! (`docs/build-log/022-reconciliation-history-and-undo`, unit 3),
//! and closing the books and the changes made in a closed period
//! (`docs/build-log/023-closed-periods`, unit 3).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::measure::{
    book, client, free_stream_port, http, in_work_directory, mebibytes, python_json,
    random_hexadecimal, read_fields, resident_kibibytes, round, set_private, time_reads, wait_for,
    write_json, Node,
};

const USAGE: &str = "Measure a large import and a large bank statement inbox on a gl-node.

Starts the built binary in a fresh directory, with P2P and signing off, and
reports one JSON line:

  import     N entries of a .bean file sent in parts, read and staged
             (finishImport), approved 2,000 at a time (approveImport), and the
             last batch undone (undoBatch): the seconds of each, the node's
             memory at its peak, and the longest a small read and a small
             write waited while each ran
  statement  N rows uploaded 5,000 at a time and booked 200 at a time, so the
             statements' file grows as a company's does: at every 25,000 rows
             the seconds of an upload, of a booking call, of a page of
             Pending with its possible duplicates, and of the list of
             uploads, and the file's size
  pending    N rows uploaded and left waiting, each alike entries the books
             have (--existing): the seconds of a page of Pending plain, with
             its suggested matches (200 rows, and 1,000), of the rows that
             have a suggestion, of a row's candidates with and without a
             search, and of 200 rows matched in one call
  cleared    N lines of the bank account's register marked cleared, 1,000 a
             call (--existing), and an entry of 999 lines on the account
             marked in one call: the seconds of a call, of a page of the
             register with each row's status (100 rows, and 1,000), of the
             register asked for the cleared rows and for the others, and of
             the page of that one entry's rows
  reconciled with --reconcile, after the lines are marked: the bank account
             reconciled to a statement that takes them, the one entry's 999
             lines left out: the seconds of `reconciling` for where the
             account stands and with the statement's sums, of the call that
             finishes it, and of the register asked for the reconciled rows
             and for the others, and how many records the file then holds
  history    with --history, after the statement: it undone and finished
             again, 1,000 of its lines set back and the entries of 1,000
             voided, and 118 statements of a day each after it, then 100
             accounts more reconciled: the seconds of the undo, of finishing
             it again, of the set-back and of a void call, of the first and
             last pages of each one's report, of the account's 120
             reconciliations with and without what changed since each, and
             of every account's last statement, and the node's memory
  closed     with --closed N (023), after the rest: 200 entries written with
             the books open, then the books closed through 2025-12-31 and
             200 written after it, and one dated in it refused: the median
             milliseconds of a write each way and of the refusal, and the
             seconds of the close;
             then, the node stopped, N entries dated in 2025 typed into its
             file with the close's time, which the node takes on its
             restart with clocks past the close, and on the restart the seconds of the count of
             changes made in a closed period, of its first and last pages of
             100 rows, and of a page of up to 10,000

Usage:
  cargo xtask measure-imports [--entries N] [--padding N] [--existing N] [--statement-rows N] [--pending-rows N] [--cleared-lines N] [--reconcile] [--history] [--closed N] [--binary PATH]

--entries N (default 50000; 0 for none) is the import's size, and --padding N
lengthens each entry's narration by N characters (520 brings 50,000 entries
near the 32 MiB an import may be). --existing N
types N entries into the books before the node starts. --statement-rows N
(default 0: none) is how many statement rows are uploaded and booked.
--pending-rows N (default 0: none) is how many are uploaded and left waiting
for the suggested matches, which needs --existing. --cleared-lines N
(default 0: none) is how many lines of the bank account are marked cleared,
which needs as many --existing. --reconcile then reconciles the bank account
to a statement that takes those lines (020; up to 20,000), and needs
--cleared-lines. --history (022) undoes it and goes on, and needs
--reconcile and at least 2,000 --cleared-lines. --closed N (023) closes
the books after everything else, and types N entries for the list of
changes made in a closed period. The
default binary is target/release/gl-node (build it with
`cargo build --release -p gl-node`). Everything stays on loopback. On a
failure the work directory and its node.log are kept, and their path printed.";

struct Options {
    entries: usize,
    existing: usize,
    statement_rows: usize,
    pending_rows: usize,
    cleared_lines: usize,
    reconcile: bool,
    history: bool,
    closed: usize,
    padding: usize,
    binary: PathBuf,
}

fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut options = Options {
        entries: 50_000,
        existing: 0,
        statement_rows: 0,
        pending_rows: 0,
        cleared_lines: 0,
        reconcile: false,
        history: false,
        closed: 0,
        padding: 0,
        binary: crate::repository_root().join("target/release/gl-node"),
    };
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let mut value = |name: &str| {
            rest.next()
                .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
        };
        let count = |name: &str, text: &String| {
            text.parse::<usize>()
                .map_err(|_| format!("{name} takes a number, not {text}"))
        };
        match argument.as_str() {
            "--entries" => options.entries = count("--entries", value("--entries")?)?,
            "--existing" => options.existing = count("--existing", value("--existing")?)?,
            "--statement-rows" => {
                options.statement_rows = count("--statement-rows", value("--statement-rows")?)?;
            }
            "--pending-rows" => {
                options.pending_rows = count("--pending-rows", value("--pending-rows")?)?;
            }
            "--cleared-lines" => {
                options.cleared_lines = count("--cleared-lines", value("--cleared-lines")?)?;
            }
            "--reconcile" => options.reconcile = true,
            "--history" => options.history = true,
            "--closed" => options.closed = count("--closed", value("--closed")?)?,
            "--padding" => options.padding = count("--padding", value("--padding")?)?,
            "--binary" => options.binary = PathBuf::from(value("--binary")?),
            _ => return Err(USAGE.to_owned()),
        }
    }
    if options.reconcile && options.cleared_lines == 0 {
        return Err(format!("--reconcile needs --cleared-lines\n\n{USAGE}"));
    }
    if options.history && !options.reconcile {
        return Err(format!("--history needs --reconcile\n\n{USAGE}"));
    }
    if options.history && options.cleared_lines < 2_000 {
        return Err(format!(
            "--history needs at least 2000 --cleared-lines: 1,000 to set back and 1,000 to void\n\n{USAGE}"
        ));
    }
    if options.reconcile && options.cleared_lines > 20_000 {
        return Err(format!(
            "--reconcile takes at most 20000 --cleared-lines, what one statement can\n\n{USAGE}"
        ));
    }
    Ok(options)
}

pub fn main(arguments: &[String]) -> ExitCode {
    let options = match parse(arguments) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    if !options.binary.exists() {
        eprintln!(
            "{} not found; build it with: cargo build --release -p gl-node",
            options.binary.display()
        );
        return ExitCode::FAILURE;
    }
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// The node's API, each request as another client: the rate limit is per
/// client, and this measures the node.
struct Server {
    port: u16,
    key: String,
    requests: AtomicUsize,
}

impl Server {
    /// A GraphQL request that must succeed: its `data`.
    fn ask(&self, query: &str, variables: Value) -> Result<Value, String> {
        let body = json!({ "query": query, "variables": variables }).to_string();
        let index = self.requests.fetch_add(1, Ordering::Relaxed);
        let (status, text) = http(
            self.port,
            "POST",
            "/graphql",
            &self.key,
            Some(&client(index + 1)),
            Some(&body),
            Duration::from_secs(900),
        )?;
        let shown = || text.chars().take(2_000).collect::<String>();
        let answer: Value =
            serde_json::from_str(&text).map_err(|_| format!("HTTP {status}: {}", shown()))?;
        if status != 200 || answer.get("errors").is_some_and(|errors| !errors.is_null()) {
            return Err(format!("HTTP {status}: {}", shown()));
        }
        Ok(answer["data"].clone())
    }

    /// [`Server::ask`], and how long the answer took.
    fn timed(&self, query: &str, variables: Value) -> Result<(Value, Duration), String> {
        let started = Instant::now();
        let data = self.ask(query, variables)?;
        Ok((data, started.elapsed()))
    }
}

const APPEND: &str =
    "mutation($input: TransactionInput!) { appendTransaction(input: $input) { txid } }";

/// A small read, or a small write, made over and over until `done`: how many
/// were made and the longest one took. One begun before `done` is waited for,
/// so a request held for the whole of the work counts in full.
fn probe(server: &Server, done: &AtomicBool, writes: bool) -> Result<(usize, Duration), String> {
    let mut made = 0;
    let mut longest = Duration::ZERO;
    while !done.load(Ordering::Relaxed) {
        let started = Instant::now();
        if writes {
            let narration = format!("Probe {}", random_hexadecimal(8));
            let input = json!({ "date": "2027-01-01", "narration": narration, "postings": [
                { "account": "Expenses:Supplies", "amount": { "number": "1", "currency": "USD" } },
                { "account": "Assets:Bank" } ] });
            server.ask(APPEND, json!({ "input": input }))?;
        } else {
            let read = r#"{ account(name: "Assets:Bank") { balances { number } } }"#;
            server.ask(read, json!({}))?;
        }
        longest = longest.max(started.elapsed());
        made += 1;
        std::thread::sleep(Duration::from_millis(if writes { 200 } else { 50 }));
    }
    Ok((made, longest))
}

/// What a small read and a small write waited while some work ran.
struct Waits {
    reads: usize,
    longest_read: Duration,
    writes: usize,
    longest_write: Duration,
}

impl Waits {
    fn fields(&self, prefix: &str) -> Vec<(String, Value)> {
        vec![
            (format!("{prefix}_reads_beside"), json!(self.reads)),
            (
                format!("{prefix}_longest_read_seconds"),
                json!(round(self.longest_read)),
            ),
            (format!("{prefix}_writes_beside"), json!(self.writes)),
            (
                format!("{prefix}_longest_write_seconds"),
                json!(round(self.longest_write)),
            ),
        ]
    }
}

/// Run `work` with a small read and a small write made over and over beside
/// it: its result, and what they waited.
fn beside<Done>(
    server: &Server,
    work: impl FnOnce() -> Result<Done, String>,
) -> Result<(Done, Waits), String> {
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| probe(server, &done, false));
        let writer = scope.spawn(|| probe(server, &done, true));
        let result = work();
        done.store(true, Ordering::Relaxed);
        let joined =
            |probe: std::thread::ScopedJoinHandle<'_, Result<(usize, Duration), String>>| {
                probe
                    .join()
                    .map_err(|_| "a probe panicked".to_owned())
                    .and_then(|made| made)
            };
        let (reads, longest_read) = joined(reader)?;
        let (writes, longest_write) = joined(writer)?;
        let waits = Waits {
            reads,
            longest_read,
            writes,
            longest_write,
        };
        Ok((result?, waits))
    })
}

/// `entries` entries as a `.bean` file's text, none of them one that
/// [`book`] types.
fn import_text(entries: usize, padding: usize) -> String {
    let padding = "x".repeat(padding);
    let mut text = String::new();
    for index in 0..entries {
        text.push_str(&format!(
            "2026-{:02}-{:02} * \"Vendor {}\" \"Imported {index}{padding}\"\n  Expenses:Supplies  {}.{:02} USD\n  Assets:Bank\n\n",
            index % 12 + 1,
            index % 28 + 1,
            index % 97,
            index % 500 + 1,
            index % 100
        ));
    }
    text
}

/// The bytes of every file under `folder`.
fn bytes_under(folder: &Path) -> u64 {
    let Ok(listed) = fs::read_dir(folder) else {
        return 0;
    };
    listed
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                bytes_under(&path)
            } else {
                entry.metadata().map(|metadata| metadata.len()).unwrap_or(0)
            }
        })
        .sum()
}

fn mebibytes_of(bytes: u64) -> f64 {
    (bytes as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0
}

/// The middle of `durations`, in milliseconds to a tenth.
fn median_milliseconds(durations: &[Duration]) -> f64 {
    let mut sorted = durations.to_vec();
    sorted.sort();
    let middle = sorted.get(sorted.len() / 2).copied().unwrap_or_default();
    (middle.as_secs_f64() * 10_000.0).round() / 10.0
}

/// The middle of `durations`, in seconds.
fn median(durations: &[Duration]) -> f64 {
    let mut sorted = durations.to_vec();
    sorted.sort();
    sorted.get(sorted.len() / 2).copied().map_or(0.0, round)
}

/// The import: sent, finished, approved to the last entry, and its last
/// batch undone.
fn measure_import(
    server: &Server,
    work: &Path,
    entries: usize,
    padding: usize,
    peak: &AtomicU64,
) -> Result<Vec<(String, Value)>, String> {
    let text = import_text(entries, padding);
    let started = Instant::now();
    let begun = server.ask(
        r#"mutation { beginImport(name: "measured.bean", source: "bean") }"#,
        json!({}),
    )?;
    let import = begun["beginImport"]
        .as_str()
        .ok_or("no import begun")?
        .to_owned();
    let parts: Vec<&[u8]> = text.as_bytes().chunks(1024 * 1024).collect();
    for (index, part) in parts.iter().enumerate() {
        server.ask(
            "mutation($id: String!, $part: Int!, $text: String!) { addToImport(id: $id, part: $part, text: $text) }",
            json!({ "id": import, "part": index + 1, "text": String::from_utf8_lossy(part) }),
        )?;
    }
    let sent = started.elapsed();
    peak.store(0, Ordering::Relaxed);
    let finish = || {
        server.timed(
            "mutation($id: String!) { finishImport(id: $id) { refusedTotal alreadyExisted import { waiting skipped } } }",
            json!({ "id": import }),
        )
    };
    let ((finished, finish_took), finish_waits) = beside(server, finish)?;
    let staged = &finished["finishImport"];
    if staged["import"]["waiting"] != json!(entries) {
        return Err(format!("the import did not stage whole: {staged}"));
    }
    let finish_peak = peak.swap(0, Ordering::Relaxed);

    let mut approvals: Vec<Duration> = Vec::new();
    let mut batches: Vec<String> = Vec::new();
    let approve = || -> Result<(), String> {
        loop {
            let (approved, took) = server.timed(
                "mutation($id: String!) { approveImport(id: $id) { batchId entered import { waiting } } }",
                json!({ "id": import }),
            )?;
            let approved = &approved["approveImport"];
            approvals.push(took);
            if let Some(batch) = approved["batchId"].as_str() {
                batches.push(batch.to_owned());
            }
            if approved["import"]["waiting"] == json!(0) {
                return Ok(());
            }
            if approved["entered"] == json!(0) {
                return Err(format!("an approval entered nothing: {approved}"));
            }
        }
    };
    let ((), approve_waits) = beside(server, approve)?;
    let approve_peak = peak.swap(0, Ordering::Relaxed);
    let approve_total: Duration = approvals.iter().sum();

    let (_, listed) = server.timed(
        "query($id: String!) { stagedImport(id: $id) { waiting approved skipped batches entries(state: APPROVED, limit: 100) { total entries { place txid } } } }",
        json!({ "id": import }),
    )?;
    let reads = time_reads(server.port, &server.key, 3_000_000)?;
    let last = batches.last().ok_or("no batch was made")?.clone();
    let undo = || {
        server.timed(
            "mutation($batch: String!) { undoBatch(batchId: $batch) { batch { changeCount } refused { code } } }",
            json!({ "batch": last }),
        )
    };
    let ((undone, undo_took), undo_waits) = beside(server, undo)?;
    let undone_changes = undone["undoBatch"]["batch"]["changeCount"].clone();
    if undone_changes.is_null() {
        return Err(format!("the batch was not undone: {undone}"));
    }

    let longest = approvals.iter().max().copied().unwrap_or_default();
    let mut fields = vec![
        ("import_entries".to_owned(), json!(entries)),
        (
            "import_mib".to_owned(),
            json!(mebibytes_of(text.len() as u64)),
        ),
        ("import_parts".to_owned(), json!(parts.len())),
        ("send_seconds".to_owned(), json!(round(sent))),
        ("finish_seconds".to_owned(), json!(round(finish_took))),
        (
            "finish_rss_mib_peak".to_owned(),
            json!(mebibytes(finish_peak)),
        ),
    ];
    fields.extend(finish_waits.fields("finish"));
    fields.extend([
        ("approvals".to_owned(), json!(approvals.len())),
        (
            "approve_seconds_total".to_owned(),
            json!(round(approve_total)),
        ),
        (
            "approve_seconds_first".to_owned(),
            json!(approvals.first().copied().map_or(0.0, round)),
        ),
        (
            "approve_seconds_median".to_owned(),
            json!(median(&approvals)),
        ),
        ("approve_seconds_longest".to_owned(), json!(round(longest))),
        (
            "approve_rss_mib_peak".to_owned(),
            json!(mebibytes(approve_peak)),
        ),
    ]);
    fields.extend(approve_waits.fields("approve"));
    fields.push(("list_seconds".to_owned(), json!(round(listed))));
    let read = read_fields("", reads);
    fields.extend(
        read.into_iter()
            .map(|(name, value)| (name.to_owned(), value)),
    );
    fields.extend([
        ("undo_changes".to_owned(), undone_changes),
        ("undo_seconds".to_owned(), json!(round(undo_took))),
    ]);
    fields.extend(undo_waits.fields("undo"));
    fields.push((
        "imports_folder_mib".to_owned(),
        json!(mebibytes_of(bytes_under(&work.join("imports")))),
    ));
    Ok(fields)
}

/// Statement row `index`: 300 a day, each unlike every other.
fn statement_row(index: usize) -> Value {
    json!({
        "date": format!(
            "{}-{:02}-{:02}",
            2026 + index / 100_800,
            index / 8_400 % 12 + 1,
            index / 300 % 28 + 1
        ),
        "amount": format!("-{}.{:02}", index % 5_000 + 1, index % 100),
        "currency": "USD",
        "description": format!("ROW {index}"),
    })
}

/// The statements: `rows` uploaded 5,000 at a time, each upload's rows
/// booked 200 at a time before the next, with what a call takes noted at
/// every 25,000 rows.
fn measure_statements(
    server: &Server,
    work: &Path,
    rows: usize,
) -> Result<Vec<(String, Value)>, String> {
    const UPLOAD: &str = "mutation($rows: [StatementRow!]!, $name: String!) { uploadBankStatement(ledgerAccount: \"Assets:Bank\", name: $name, rows: $rows) { added } }";
    const PAGE: &str =
        "{ bankInbox(source: FILE, first: 1000) { total transactions { transactionId } } }";
    const MARKED: &str = "{ bankInbox(ledgerAccount: \"Assets:Bank\", first: 200) { total transactions { transactionId possibleDuplicate { txid transactionId } } } }";
    const CLASSIFY: &str = "mutation($items: [ClassifyInput!]!) { classifyBankTransactions(items: $items) { ok code } }";
    const UPLOADS: &str = "{ statementUploads { id waiting } }";
    let file = work.join("statement-inbox.json");
    let started = Instant::now();
    let mut marks: Vec<Value> = Vec::new();
    let mut stopped = Value::Null;
    let mut sent = 0;
    let mut booked_rows = 0;
    while sent < rows {
        let count = 5_000.min(rows - sent);
        let batch: Vec<Value> = (sent..sent + count).map(statement_row).collect();
        let name = format!("statement-{}.csv", sent / 5_000 + 1);
        let upload = server.timed(UPLOAD, json!({ "rows": batch, "name": name }));
        let (_, upload_took) = match upload {
            Ok(uploaded) => uploaded,
            Err(refusal) => {
                stopped = json!(format!("after {sent} rows: {refusal}"));
                break;
            }
        };
        sent += count;
        let noted = sent % 25_000 == 0 || sent == rows;
        let marked = if noted {
            Some(server.timed(MARKED, json!({}))?.1)
        } else {
            None
        };
        let mut bookings: Vec<Duration> = Vec::new();
        loop {
            let page = server.ask(PAGE, json!({}))?;
            let waiting = page["bankInbox"]["transactions"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if waiting.is_empty() {
                break;
            }
            for lot in waiting.chunks(200) {
                let items: Vec<Value> = lot
                    .iter()
                    .map(|row| {
                        json!({ "transactionId": row["transactionId"],
                            "account": "Expenses:Supplies" })
                    })
                    .collect();
                let (booked, took) = server.timed(CLASSIFY, json!({ "items": items }))?;
                let all = booked["classifyBankTransactions"].as_array();
                let all = all.ok_or_else(|| format!("no bookings: {booked}"))?;
                bookings.push(took);
                // A refusal (the books full, say) ends the measurement
                // where it stands, with what it measured.
                booked_rows += all.iter().filter(|one| one["ok"] == json!(true)).count();
                if let Some(refused) = all.iter().find(|one| one["ok"] != json!(true)) {
                    stopped = json!(format!(
                        "after {booked_rows} rows booked, a booking was refused: {}",
                        refused["code"]
                    ));
                    break;
                }
            }
            if !stopped.is_null() {
                break;
            }
        }
        // A stop is noted too, with no page timed.
        if noted || !stopped.is_null() {
            let (_, uploads) = server.timed(UPLOADS, json!({}))?;
            let bytes = fs::metadata(&file)
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            marks.push(json!({
                "rows": sent,
                "upload_seconds": round(upload_took),
                "booking_call_seconds": median(&bookings),
                "pending_page_seconds": marked.map(round),
                "uploads_list_seconds": round(uploads),
                "file_mib": mebibytes_of(bytes),
            }));
        }
        if !stopped.is_null() {
            break;
        }
    }
    Ok(vec![
        ("statement_rows".to_owned(), json!(sent)),
        ("statement_rows_booked".to_owned(), json!(booked_rows)),
        (
            "statement_seconds_total".to_owned(),
            json!(round(started.elapsed())),
        ),
        ("statement_stopped".to_owned(), stopped),
        ("statement_at".to_owned(), json!(marks)),
    ])
}

/// Pending row `index`: alike entry `index * 7` of the books [`book`] types,
/// on its date, on the bank account, of its amount.
fn pending_row(index: usize) -> Value {
    let entry = index * 7;
    json!({
        "date": format!("2025-{:02}-{:02}", entry % 12 + 1, entry % 28 + 1),
        "amount": format!("-{}.{:02}", entry % 500 + 1, entry % 100),
        "currency": "USD",
        "description": format!("PENDING {index}"),
    })
}

/// The middle of three askings of `query`, in seconds, and the last answer.
fn asked_thrice(server: &Server, query: &str, variables: &Value) -> Result<(Value, f64), String> {
    let mut took = Vec::new();
    let mut answer = Value::Null;
    for _ in 0..3 {
        let (data, elapsed) = server.timed(query, variables.clone())?;
        took.push(elapsed);
        answer = data;
    }
    Ok((answer, median(&took)))
}

/// Pending's suggested matches (018 unit 5): `rows` uploaded and left
/// waiting, each alike entries of the books, and what each read takes.
fn measure_pending(server: &Server, rows: usize) -> Result<Vec<(String, Value)>, String> {
    const UPLOAD: &str = "mutation($rows: [StatementRow!]!, $name: String!) { uploadBankStatement(ledgerAccount: \"Assets:Bank\", name: $name, rows: $rows) { added } }";
    const PLAIN: &str = "{ bankInbox(ledgerAccount: \"Assets:Bank\", first: 200) { total transactions { transactionId date amount { number currency } description } } }";
    const SUGGESTED: &str = "query($first: Int!, $only: Boolean!) { bankInbox(ledgerAccount: \"Assets:Bank\", first: $first, suggested: $only) { total transactions { transactionId date amount { number currency } description suggestedMatches { txid date payee narration line postings { account amount { number currency } bankLine } } } } }";
    const CANDIDATES: &str = "query($row: String!, $search: String) { bankMatchCandidates(transactionId: $row, search: $search, first: 50) { total candidates { txid date payee narration line postings { account amount { number currency } } } } }";
    const MATCH: &str =
        "mutation($items: [MatchInput!]!) { matchBankTransactions(items: $items) { ok code } }";
    let mut sent = 0;
    while sent < rows {
        let count = 5_000.min(rows - sent);
        let batch: Vec<Value> = (sent..sent + count).map(pending_row).collect();
        let name = format!("pending-{}.csv", sent / 5_000 + 1);
        server.ask(UPLOAD, json!({ "rows": batch, "name": name }))?;
        sent += count;
    }
    let (_, plain) = asked_thrice(server, PLAIN, &json!({}))?;
    let page = |first: usize, only: bool| {
        asked_thrice(server, SUGGESTED, &json!({ "first": first, "only": only }))
    };
    let (shown, of_200) = page(200, false)?;
    let (_, of_1000) = page(1_000, false)?;
    let (only, filtered) = page(200, true)?;
    let waiting = shown["bankInbox"]["transactions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let suggested: usize = waiting
        .iter()
        .map(|row| row["suggestedMatches"].as_array().map_or(0, Vec::len))
        .sum();
    let first = waiting.first().ok_or("no row waits")?;
    let row = first["transactionId"].clone();
    let (found, candidates) =
        asked_thrice(server, CANDIDATES, &json!({ "row": row, "search": null }))?;
    let search = json!({ "row": row, "search": "supplier 7" });
    let (_, searched) = asked_thrice(server, CANDIDATES, &search)?;
    // Each of the page's rows to the first entry it is suggested: two rows
    // alike are suggested one entry, which the second is refused.
    let items: Vec<Value> = waiting
        .iter()
        .filter_map(|row| {
            let entry = row["suggestedMatches"].get(0)?;
            Some(json!({ "transactionId": row["transactionId"], "txid": entry["txid"] }))
        })
        .collect();
    let (made, matching) = server.timed(MATCH, json!({ "items": items }))?;
    let made = made["matchBankTransactions"].as_array();
    let matched = made.map_or(0, |made| {
        let made = made.iter();
        made.filter(|one| one["ok"] == json!(true)).count()
    });
    let (after, of_200_after) = page(200, false)?;
    Ok(vec![
        ("pending_rows".to_owned(), json!(sent)),
        ("pending_page_plain_seconds".to_owned(), json!(plain)),
        ("pending_page_200_seconds".to_owned(), json!(of_200)),
        ("pending_page_200_suggestions".to_owned(), json!(suggested)),
        ("pending_page_1000_seconds".to_owned(), json!(of_1000)),
        (
            "pending_with_a_suggestion".to_owned(),
            only["bankInbox"]["total"].clone(),
        ),
        ("pending_suggested_only_seconds".to_owned(), json!(filtered)),
        (
            "candidates_of_a_row".to_owned(),
            found["bankMatchCandidates"]["total"].clone(),
        ),
        ("candidates_seconds".to_owned(), json!(candidates)),
        ("candidates_searched_seconds".to_owned(), json!(searched)),
        ("match_call_items".to_owned(), json!(items.len())),
        ("match_call_matched".to_owned(), json!(matched)),
        ("match_call_seconds".to_owned(), json!(round(matching))),
        (
            "pending_rows_after".to_owned(),
            after["bankInbox"]["total"].clone(),
        ),
        (
            "pending_page_200_after_seconds".to_owned(),
            json!(of_200_after),
        ),
    ])
}

/// An entry of many lines: 999 on the bank account, each of its own amount,
/// and one beside.
fn many_lines_entry() -> Value {
    let mut lines: Vec<Value> = (1..=999)
        .map(|index| {
            let number = format!("-{}.{:02}", index / 100, index % 100);
            json!({ "account": "Assets:Bank", "amount": { "number": number, "currency": "USD" } })
        })
        .collect();
    // 1 + 2 + … + 999 hundredths.
    lines.push(json!({ "account": "Expenses:Supplies",
        "amount": { "number": "4995.00", "currency": "USD" } }));
    json!({ "date": "2025-12-30", "narration": "Many lines", "postings": lines })
}

/// Cleared marks (019 unit 3): `lines` of the bank account's register marked
/// 1,000 a call, an entry of 999 lines on the account marked in one call,
/// and what the register takes with the marks and with its filter.
fn measure_cleared(server: &Server, lines: usize) -> Result<Vec<(String, Value)>, String> {
    const ROWS: &str = "query($offset: Int!) { register(account: \"Assets:Bank\", oldestFirst: true, limit: 1000, offset: $offset) { txid line } }";
    const SET: &str = "mutation($lines: [ClearedLineInput!]!) { setCleared(lines: $lines) { ok } }";
    const PLAIN: &str = "query($limit: Int!) { registerPage(account: \"Assets:Bank\", limit: $limit) { total rows { id date amount { number currency } balance { number currency } } } }";
    const MARKED: &str = "query($limit: Int!, $cleared: [ClearedStatus!], $from: Date, $to: Date) { registerPage(account: \"Assets:Bank\", limit: $limit, cleared: $cleared, from: $from, to: $to) { total rows { id txid date amount { number currency } balance { number currency } line bankLine cleared } } }";
    let (_, plain) = asked_thrice(server, PLAIN, &json!({ "limit": 100 }))?;
    let (_, plain_1000) = asked_thrice(server, PLAIN, &json!({ "limit": 1_000 }))?;
    // How many of `answer`'s lines a `setCleared` call did.
    let done_of = |answer: &Value| {
        answer["setCleared"].as_array().map_or(0, |done| {
            let done = done.iter();
            done.filter(|line| line["ok"] == json!(true)).count()
        })
    };

    // Tick `lines` rows, the oldest first, a page of the register a call.
    // The calls of a full 1,000 lines are the ones timed.
    let mut calls = Vec::new();
    let mut marked = 0;
    while marked < lines {
        let rows = server.ask(ROWS, json!({ "offset": marked }))?;
        let rows = rows["register"].as_array().cloned().unwrap_or_default();
        let wanted: Vec<Value> = rows
            .iter()
            .take(lines - marked)
            .map(|row| json!({ "txid": row["txid"], "line": row["line"], "cleared": true }))
            .collect();
        if wanted.is_empty() {
            return Err(format!(
                "the bank account has {marked} lines, fewer than the {lines} to mark: give more with --existing"
            ));
        }
        let (done, took) = server.timed(SET, json!({ "lines": wanted }))?;
        let done = done_of(&done);
        if done != wanted.len() {
            return Err(format!("{done} of {} lines were marked", wanted.len()));
        }
        marked += wanted.len();
        if wanted.len() == 1_000 {
            calls.push(took);
        }
    }
    let page = |limit: usize, cleared: Value| {
        asked_thrice(
            server,
            MARKED,
            &json!({ "limit": limit, "cleared": cleared }),
        )
    };
    let (_, of_100) = page(100, Value::Null)?;
    let (_, of_1000) = page(1_000, Value::Null)?;
    let (ticked, only_ticked) = page(100, json!(["CLEARED"]))?;
    let (unticked, only_unticked) = page(100, json!(["NOT_CLEARED"]))?;

    // One entry with 999 lines on the account: marked in one call, and read
    // as a page of its own.
    let entry = server.ask(APPEND, json!({ "input": many_lines_entry() }))?;
    let entry = entry["appendTransaction"]["txid"].clone();
    let its_lines: Vec<Value> = (0..999)
        .map(|line| json!({ "txid": entry, "line": line, "cleared": true }))
        .collect();
    let (done, one_entry) = server.timed(SET, json!({ "lines": its_lines }))?;
    let done = done_of(&done);
    if done != 999 {
        return Err(format!("{done} of the 999 lines of one entry were marked"));
    }
    let on_its_day = json!({ "limit": 1_000, "cleared": null, "from": "2025-12-30",
        "to": "2025-12-30" });
    let (its_page, its_rows) = asked_thrice(server, MARKED, &on_its_day)?;
    let (ticked_after, only_ticked_after) = page(100, json!(["CLEARED"]))?;
    Ok(vec![
        ("cleared_lines".to_owned(), json!(marked)),
        ("register_page_100_plain_seconds".to_owned(), json!(plain)),
        (
            "register_page_1000_plain_seconds".to_owned(),
            json!(plain_1000),
        ),
        (
            "cleared_call_1000_seconds".to_owned(),
            json!(median(&calls)),
        ),
        ("register_page_100_seconds".to_owned(), json!(of_100)),
        ("register_page_1000_seconds".to_owned(), json!(of_1000)),
        (
            "register_cleared_total".to_owned(),
            ticked["registerPage"]["total"].clone(),
        ),
        ("register_cleared_seconds".to_owned(), json!(only_ticked)),
        (
            "register_not_cleared_total".to_owned(),
            unticked["registerPage"]["total"].clone(),
        ),
        (
            "register_not_cleared_seconds".to_owned(),
            json!(only_unticked),
        ),
        (
            "cleared_call_one_entry_seconds".to_owned(),
            json!(round(one_entry)),
        ),
        (
            "register_one_entry_rows".to_owned(),
            its_page["registerPage"]["total"].clone(),
        ),
        ("register_one_entry_seconds".to_owned(), json!(its_rows)),
        (
            "register_cleared_total_after".to_owned(),
            ticked_after["registerPage"]["total"].clone(),
        ),
        (
            "register_cleared_after_seconds".to_owned(),
            json!(only_ticked_after),
        ),
    ])
}

/// Reconciling (020 unit 3), after [`measure_cleared`]: where the bank
/// account stands, what a statement of the year's end comes to, the call
/// that finishes it, and the register asked for the reconciled rows and for
/// the others. The statement takes every line marked but the 999 of the one
/// entry of many lines, which the calls leave out.
fn measure_reconciled(server: &Server) -> Result<Vec<(String, Value)>, String> {
    const STANDS: &str = "query($date: Date, $ending: Decimal, $leaveOut: [StatementLine!]) { reconciling(account: \"Assets:Bank\", statementDate: $date, endingBalance: $ending, leaveOut: $leaveOut) { lastStatementDate lastEndingBalance { number } beginningBalance { number } beginningBalanceOff { number } payments { count total { number } } deposits { count total { number } } clearedBalance { number } difference { number } } }";
    const FINISH: &str = "mutation($ending: Decimal!, $leaveOut: [StatementLine!]) { reconcileAccount(account: \"Assets:Bank\", statementDate: \"2025-12-31\", endingBalance: $ending, leaveOut: $leaveOut) { lines } }";
    const ONE_DAY: &str = "{ register(account: \"Assets:Bank\", from: \"2025-12-30\", to: \"2025-12-30\", limit: 1000) { txid line } }";
    const LISTED: &str = "query($cleared: [ClearedStatus!]) { registerPage(account: \"Assets:Bank\", limit: 100, cleared: $cleared) { total rows { id txid date amount { number currency } balance { number currency } line bankLine cleared } } }";
    let one_day = server.ask(ONE_DAY, json!({}))?;
    let leave_out: Vec<Value> = one_day["register"]
        .as_array()
        .map(|rows| rows.iter())
        .into_iter()
        .flatten()
        .map(|row| json!({ "txid": row["txid"], "line": row["line"] }))
        .collect();
    let (_, start) = asked_thrice(server, STANDS, &json!({}))?;
    let statement = json!({ "date": "2025-12-31", "leaveOut": leave_out });
    let (sums, before) = asked_thrice(server, STANDS, &statement)?;
    let sums = &sums["reconciling"];
    let counted = |lines: &str| sums[lines]["count"].as_u64().unwrap_or(0);
    let lines = counted("payments") + counted("deposits");
    let ending = sums["clearedBalance"]["number"].clone();
    let finish = json!({ "ending": ending, "leaveOut": leave_out });
    let (made, finished) = server.timed(FINISH, finish)?;
    let made = made["reconcileAccount"]["lines"].as_u64().unwrap_or(0);
    if made != lines || lines == 0 {
        return Err(format!(
            "the statement was said to take {lines} lines, and the call took {made}"
        ));
    }
    let (stands, after) = asked_thrice(server, STANDS, &json!({}))?;
    let stands = &stands["reconciling"];
    let off = stands["beginningBalanceOff"]["number"].as_str();
    let off = off.and_then(|off| off.parse::<f64>().ok());
    if stands["lastStatementDate"] != json!("2025-12-31") || off != Some(0.0) {
        return Err(format!(
            "after the statement the account stands at {stands}"
        ));
    }
    let listed = |cleared: Value| asked_thrice(server, LISTED, &json!({ "cleared": cleared }));
    let (reconciled, only_reconciled) = listed(json!(["RECONCILED"]))?;
    let (others, only_others) = listed(json!(["NOT_CLEARED", "CLEARED"]))?;
    Ok(vec![
        ("reconciled_lines".to_owned(), json!(made)),
        ("reconciled_left_out".to_owned(), json!(leave_out.len())),
        ("reconciling_start_seconds".to_owned(), json!(start)),
        ("reconciling_statement_seconds".to_owned(), json!(before)),
        ("reconcile_call_seconds".to_owned(), json!(round(finished))),
        ("reconciling_after_seconds".to_owned(), json!(after)),
        (
            "register_reconciled_total".to_owned(),
            reconciled["registerPage"]["total"].clone(),
        ),
        (
            "register_reconciled_seconds".to_owned(),
            json!(only_reconciled),
        ),
        (
            "register_not_reconciled_total".to_owned(),
            others["registerPage"]["total"].clone(),
        ),
        (
            "register_not_reconciled_seconds".to_owned(),
            json!(only_others),
        ),
    ])
}

/// How many of a `setCleared` or `voidTransactions` answer's items are done.
fn done_in(answer: &Value, field: &str) -> usize {
    answer[field].as_array().map_or(0, |done| {
        let done = done.iter();
        done.filter(|item| item["ok"] == json!(true)).count()
    })
}

/// Undoing and history (022 unit 3), after [`measure_reconciled`]: the
/// year's statement undone and finished again, so that its lines are each
/// on two reconciliations; 1,000 of them set back and the entries of 1,000
/// others voided; the report of each, a page of its lines and of what
/// changed, at the start and at the end; 118 statements after it, a day
/// each, of one cheque each, so that the account has 120; the account's
/// history with what changed since each and without; and 100 accounts more
/// reconciled, and every account's last statement.
fn measure_history(server: &Server) -> Result<Vec<(String, Value)>, String> {
    const LISTED: &str = "{ reconciliations(account: \"Assets:Bank\") { id lines } }";
    const UNDO: &str =
        "mutation($id: String!) { undoReconciliation(id: $id, expected: [$id]) { undone } }";
    const STANDS: &str = "query($date: Date!) { reconciling(account: \"Assets:Bank\", statementDate: $date) { clearedBalance { number } } }";
    const FINISH: &str = "mutation($account: String!, $date: Date!, $ending: Decimal!) { reconcileAccount(account: $account, statementDate: $date, endingBalance: $ending) { id lines } }";
    const RECONCILED: &str = "{ registerPage(account: \"Assets:Bank\", limit: 1000, cleared: [RECONCILED]) { rows { txid line } } }";
    const SET: &str = "mutation($lines: [ClearedLineInput!]!) { setCleared(lines: $lines) { ok } }";
    const VOID: &str = "mutation($txids: [TxId!]!) { voidTransactions(txids: $txids) { ok } }";
    const REPORT: &str = "query($id: String!, $linesOffset: Int!, $changesOffset: Int!) { reconciliation(id: $id) { id reconciliation { id undone lines changedSince { number currency } } lines(limit: 1000, offset: $linesOffset) { total rows { entryId txid line held date payee narration amount { number currency } cleared } } changes(limit: 1000, offset: $changesOffset) { total rows { kind entryId txid line amount { number currency } enteredBy enteredByName at } } } }";
    const HISTORY: &str = "{ reconciliations(account: \"Assets:Bank\") { id account statementDate endingBalance { number currency } lines finishedAt finishedBy finishedByName beginningBalance { number } payments { count total { number } } deposits { count total { number } } complete undone undoneAt undoneBy undoneByName changedSince { number currency } } }";
    const HISTORY_PLAIN: &str = "{ reconciliations(account: \"Assets:Bank\") { id account statementDate endingBalance { number currency } lines finishedAt finishedBy finishedByName beginningBalance { number } payments { count total { number } } deposits { count total { number } } complete undone undoneAt undoneBy undoneByName } }";
    const LAST: &str = "{ lastStatements { id account statementDate endingBalance { number currency } lines finishedAt undone changedSince { number currency } } }";
    const ONE_DAY: &str = "{ register(account: \"Assets:Bank\", from: \"2025-12-30\", to: \"2025-12-30\", limit: 1000) { txid line } }";
    const OPEN: &str =
        "mutation($accounts: [AccountToOpen!]!) { openAccounts(accounts: $accounts) { opened } }";

    // The year's statement undone, and finished again of the same lines.
    let listed = server.ask(LISTED, json!({}))?;
    let year = listed["reconciliations"][0].clone();
    let first = year["id"]
        .as_str()
        .ok_or("no reconciliation to undo")?
        .to_owned();
    let (undone, undo_call) = server.timed(UNDO, json!({ "id": first }))?;
    if undone["undoReconciliation"] != json!([{ "undone": true }]) {
        return Err(format!("the undo answered {undone}"));
    }
    let finish = |account: &str, date: &str| -> Result<(Value, Duration), String> {
        let stands = server.ask(STANDS, json!({ "date": date }))?;
        let ending = stands["reconciling"]["clearedBalance"]["number"].clone();
        let finished = json!({ "account": account, "date": date, "ending": ending });
        server.timed(FINISH, finished)
    };
    // The entry of many lines, which the statement left out, unticked, so
    // that finishing it again takes the same lines.
    let many: Vec<Value> = server.ask(ONE_DAY, json!({}))?["register"]
        .as_array()
        .map(|rows| rows.iter())
        .into_iter()
        .flatten()
        .map(|row| json!({ "txid": row["txid"], "line": row["line"], "cleared": false }))
        .collect();
    server.ask(SET, json!({ "lines": many }))?;
    let (again, again_call) = finish("Assets:Bank", "2025-12-31")?;
    let again = &again["reconcileAccount"];
    if again["lines"] != year["lines"] {
        return Err(format!(
            "finished again of {}, not {}",
            again["lines"], year["lines"]
        ));
    }
    let second = again["id"].as_str().ok_or("no id")?.to_owned();

    // 1,000 lines set back in one call; then the entries of 1,000 others
    // voided, 100 a call.
    let rows = server.ask(RECONCILED, json!({}))?;
    let rows = rows["registerPage"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let back: Vec<Value> = rows
        .iter()
        .map(|row| json!({ "txid": row["txid"], "line": row["line"], "cleared": false }))
        .collect();
    let (done, set_back_call) = server.timed(SET, json!({ "lines": back }))?;
    if done_in(&done, "setCleared") != 1_000 {
        return Err(format!(
            "{} of 1,000 lines were set back",
            done_in(&done, "setCleared")
        ));
    }
    let rows = server.ask(RECONCILED, json!({}))?;
    let rows = rows["registerPage"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if rows.len() != 1_000 {
        return Err(format!(
            "{} lines reconciled to void, not 1,000",
            rows.len()
        ));
    }
    let mut void_calls = Vec::new();
    for batch in rows.chunks(100) {
        let voided: Vec<Value> = batch.iter().map(|row| row["txid"].clone()).collect();
        let (done, took) = server.timed(VOID, json!({ "txids": voided }))?;
        if done_in(&done, "voidTransactions") != batch.len() {
            return Err(format!("a void call answered {done}"));
        }
        void_calls.push(took);
    }

    // Each report's first pages, and its last: the last page of its lines
    // with the last of its changes.
    let report = |identifier: &str, lines_offset: u64, changes_offset: u64| {
        let asked = json!({ "id": identifier, "linesOffset": lines_offset,
            "changesOffset": changes_offset });
        asked_thrice(server, REPORT, &asked)
    };
    let last_offset = |answer: &Value, list: &str| {
        let total = answer["reconciliation"][list]["total"]
            .as_u64()
            .unwrap_or(0);
        total.saturating_sub(1) / 1_000 * 1_000
    };
    let (standing, standing_first) = report(&second, 0, 0)?;
    let (_, standing_last) = report(
        &second,
        last_offset(&standing, "lines"),
        last_offset(&standing, "changes"),
    )?;
    let standing = &standing["reconciliation"];
    let lines_total = standing["lines"]["total"].as_u64().unwrap_or(0);
    let (undone_report, undone_first) = report(&first, 0, 0)?;
    let (_, undone_last_page) = report(
        &first,
        last_offset(&undone_report, "lines"),
        last_offset(&undone_report, "changes"),
    )?;
    let undone_report = &undone_report["reconciliation"];
    let undone_changes = undone_report["changes"]["total"].as_u64().unwrap_or(0);

    // 118 statements more, a day each from 2026-01-01, of one cheque
    // ticked that day.
    let days = [(1, 31), (2, 28), (3, 31), (4, 30)]
        .into_iter()
        .flat_map(|(month, length)| {
            (1..=length).map(move |day| format!("2026-{month:02}-{day:02}"))
        });
    let mut daily_calls = Vec::new();
    for (index, date) in days.take(118).enumerate() {
        let cheque = json!({ "date": date, "narration": format!("Cheque {index}"), "postings": [
            { "account": "Expenses:Supplies", "amount": { "number": "1.00", "currency": "USD" } },
            { "account": "Assets:Bank", "amount": { "number": "-1.00", "currency": "USD" } } ] });
        let entered = server.ask(APPEND, json!({ "input": cheque }))?;
        let written = entered["appendTransaction"]["txid"].clone();
        let tick = json!([{ "txid": written, "line": 1, "cleared": true }]);
        server.ask(SET, json!({ "lines": tick }))?;
        let (finished, took) = finish("Assets:Bank", &date)?;
        if finished["reconcileAccount"]["lines"] != json!(1) {
            return Err(format!("the statement of {date} answered {finished}"));
        }
        daily_calls.push(took);
    }
    let (history, history_seconds) = asked_thrice(server, HISTORY, &json!({}))?;
    let reconciliations = history["reconciliations"].as_array().map_or(0, Vec::len);
    let (_, history_plain) = asked_thrice(server, HISTORY_PLAIN, &json!({}))?;

    // 100 accounts more, each with a line of one entry, ticked in one call
    // and reconciled a call each.
    let branches: Vec<String> = (1..=100)
        .map(|index| format!("Assets:Branch{index:03}"))
        .collect();
    let chart: Vec<Value> = branches
        .iter()
        .map(|name| json!({ "name": name, "date": "2025-01-01" }))
        .collect();
    server.ask(OPEN, json!({ "accounts": chart }))?;
    let mut postings: Vec<Value> = branches
        .iter()
        .map(|name| json!({ "account": name, "amount": { "number": "1.00", "currency": "USD" } }))
        .collect();
    postings.push(json!({ "account": "Expenses:Supplies",
        "amount": { "number": "-100.00", "currency": "USD" } }));
    let entry = json!({ "date": "2026-01-15", "narration": "Branch floats", "postings": postings });
    let entered = server.ask(APPEND, json!({ "input": entry }))?;
    let written = entered["appendTransaction"]["txid"].clone();
    let ticks: Vec<Value> = (0..100)
        .map(|line| json!({ "txid": written, "line": line, "cleared": true }))
        .collect();
    server.ask(SET, json!({ "lines": ticks }))?;
    for branch in &branches {
        let ending = json!({ "account": branch, "date": "2026-01-31", "ending": "1.00" });
        server.ask(FINISH, ending)?;
    }
    let (last, last_seconds) = asked_thrice(server, LAST, &json!({}))?;
    let accounts = last["lastStatements"].as_array().map_or(0, Vec::len);
    Ok(vec![
        ("undo_call_seconds".to_owned(), json!(round(undo_call))),
        (
            "reconcile_again_call_seconds".to_owned(),
            json!(round(again_call)),
        ),
        (
            "set_back_call_1000_seconds".to_owned(),
            json!(round(set_back_call)),
        ),
        (
            "void_call_100_seconds".to_owned(),
            json!(median(&void_calls)),
        ),
        ("report_lines".to_owned(), json!(lines_total)),
        (
            "report_changes".to_owned(),
            standing["changes"]["total"].clone(),
        ),
        (
            "report_first_page_seconds".to_owned(),
            json!(standing_first),
        ),
        ("report_last_page_seconds".to_owned(), json!(standing_last)),
        ("undone_report_changes".to_owned(), json!(undone_changes)),
        (
            "undone_report_first_page_seconds".to_owned(),
            json!(undone_first),
        ),
        (
            "undone_report_last_page_seconds".to_owned(),
            json!(undone_last_page),
        ),
        (
            "daily_reconcile_call_seconds".to_owned(),
            json!(median(&daily_calls)),
        ),
        ("history_reconciliations".to_owned(), json!(reconciliations)),
        ("history_seconds".to_owned(), json!(history_seconds)),
        (
            "history_without_changed_since_seconds".to_owned(),
            json!(history_plain),
        ),
        ("last_statements_accounts".to_owned(), json!(accounts)),
        ("last_statements_seconds".to_owned(), json!(last_seconds)),
    ])
}

/// The closing date's check on every write (023 unit 3): 200 entries
/// written with the books open, the books closed through 2025-12-31, 200
/// written after that date and one dated before it refused. The fields,
/// and the close's time, which the entries typed for
/// [`measure_exceptions`] are given.
fn measure_closing(server: &Server) -> Result<(Vec<(String, Value)>, String), String> {
    const CLOSE: &str = "mutation($date: Date) { setClosingDate(date: $date) { closingDate at } }";
    let entry = |date: String, index: usize| {
        json!({ "date": date, "narration": format!("Written {index}"), "postings": [
            { "account": "Expenses:Supplies", "amount": { "number": "1.00", "currency": "USD" } },
            { "account": "Assets:Bank" } ] })
    };
    let write = |index: usize| -> Result<Duration, String> {
        let date = format!("2026-{:02}-{:02}", index % 12 + 1, index % 28 + 1);
        let input = entry(date, index);
        let (_, took) = server.timed(APPEND, json!({ "input": input }))?;
        Ok(took)
    };
    let open: Vec<Duration> = (0..200).map(write).collect::<Result<_, _>>()?;
    let (closed, close_call) = server.timed(CLOSE, json!({ "date": "2025-12-31" }))?;
    let at = closed["setClosingDate"]["at"]
        .as_str()
        .ok_or_else(|| format!("the close answered {closed}"))?
        .to_owned();
    let shut: Vec<Duration> = (200..400).map(write).collect::<Result<_, _>>()?;
    let started = Instant::now();
    let refused = server.ask(
        APPEND,
        json!({ "input": entry("2025-06-01".to_owned(), 400) }),
    );
    let refusal_call = started.elapsed();
    match refused {
        Err(message) if message.contains("PERIOD_CLOSED") => {}
        other => return Err(format!("a write in the closed period answered {other:?}")),
    }
    let fields = vec![
        (
            "write_open_books_milliseconds_median".to_owned(),
            json!(median_milliseconds(&open)),
        ),
        ("close_call_seconds".to_owned(), json!(round(close_call))),
        (
            "write_closed_books_milliseconds_median".to_owned(),
            json!(median_milliseconds(&shut)),
        ),
        (
            "refused_write_milliseconds".to_owned(),
            json!(median_milliseconds(&[refusal_call])),
        ),
    ];
    Ok((fields, at))
}

/// `entries` entries dated in 2025, each written at `at` as a server apart
/// would have written them, as a `.bean` file's text: none alike another,
/// or one that [`book`] types.
fn apart_text(entries: usize, at: &str) -> String {
    let mut text = String::new();
    for index in 0..entries {
        text.push_str(&format!(
            "\n2025-{:02}-{:02} * \"Apart {}\" \"Written apart {index}\"\n  entered-at: \"{at}\"\n  Expenses:Supplies  {}.{:02} USD\n  Assets:Bank\n",
            index % 12 + 1,
            index % 28 + 1,
            index % 97,
            index % 500 + 1,
            index % 100
        ));
    }
    text
}

/// The changes made in a closed period (023 unit 3), once `entries` are
/// typed as written after the close: the count, the first and last pages
/// of 100 rows, and a page of up to 10,000, each at the middle of three.
fn measure_exceptions(server: &Server, entries: usize) -> Result<Vec<(String, Value)>, String> {
    const COUNT: &str = "{ closedPeriodExceptionCount }";
    const PAGE: &str = "query($limit: Int!, $offset: Int!) { closedPeriodExceptions(limit: $limit, offset: $offset) { total rows { kind entryId txid date payee narration account enteredBy enteredByName at closingDate } } }";
    let (counted, count_seconds) = asked_thrice(server, COUNT, &json!({}))?;
    if counted["closedPeriodExceptionCount"] != json!(entries) {
        return Err(format!("{entries} typed apart, and the count is {counted}"));
    }
    let page = |limit: usize, offset: usize| {
        asked_thrice(server, PAGE, &json!({ "limit": limit, "offset": offset }))
    };
    let (first, first_page) = page(100, 0)?;
    let rows = first["closedPeriodExceptions"]["rows"]
        .as_array()
        .map_or(0, Vec::len);
    if rows != entries.min(100) {
        return Err(format!("the first page has {rows} rows: {first}"));
    }
    let (_, last_page) = page(100, entries.saturating_sub(1) / 100 * 100)?;
    let (whole, whole_page) = page(10_000, 0)?;
    let rows = whole["closedPeriodExceptions"]["rows"]
        .as_array()
        .map_or(0, Vec::len);
    Ok(vec![
        ("exceptions".to_owned(), json!(entries)),
        ("exception_count_seconds".to_owned(), json!(count_seconds)),
        (
            "exceptions_first_page_seconds".to_owned(),
            json!(first_page),
        ),
        ("exceptions_last_page_seconds".to_owned(), json!(last_page)),
        ("exceptions_large_page_rows".to_owned(), json!(rows)),
        (
            "exceptions_large_page_seconds".to_owned(),
            json!(whole_page),
        ),
    ])
}

fn run(options: &Options) -> Result<(), String> {
    in_work_directory("gl-node-measure-imports-", |work| {
        let port = free_stream_port()?;
        let key = random_hexadecimal(32);
        let configuration = json!({
            "ledgerPath": "ledger.bean",
            "port": port,
            "auth": { "enabled": true, "apiKey": "" },
            "trustedProxies": ["127.0.0.1"],
            "allowedHosts": ["127.0.0.1"],
            // The operator key makes every request: its limit at the most.
            "http": { "rateLimit": { "perKey": 6000 } },
        });
        write_json(&work.join("gl-node.config.json"), &configuration)?;
        let books = work.join("ledger.bean");
        fs::write(&books, book(options.existing)).map_err(|error| error.to_string())?;
        set_private(&books)?;

        let started = Instant::now();
        let mut node = Node::start(&options.binary, work, &key)?;
        let health = ["/health".to_owned()];
        let log = work.join("node.log");
        wait_for(
            &mut node,
            port,
            &health,
            &key,
            &log,
            Duration::from_secs(600),
        )?;
        let boot = started.elapsed();
        let process_identifier = node.child.id();
        let server = Server {
            port,
            key: key.clone(),
            requests: AtomicUsize::new(0),
        };
        let mut fields: Vec<(String, Value)> = vec![
            ("existing_entries".to_owned(), json!(options.existing)),
            ("boot_seconds".to_owned(), json!(round(boot))),
            (
                "rss_mib_booted".to_owned(),
                json!(mebibytes(resident_kibibytes(process_identifier))),
            ),
        ];

        // The node's memory, sampled ten times a second, at its highest
        // since a phase last cleared it.
        let peak = AtomicU64::new(0);
        let over = AtomicBool::new(false);
        // With --closed, when the books were closed (023).
        let mut closed_at: Option<String> = None;
        let measured = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    peak.fetch_max(resident_kibibytes(process_identifier), Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            let measured = (|| -> Result<Vec<(String, Value)>, String> {
                let mut fields = Vec::new();
                if options.entries > 0 {
                    fields.extend(measure_import(
                        &server,
                        work,
                        options.entries,
                        options.padding,
                        &peak,
                    )?);
                }
                if options.statement_rows > 0 {
                    peak.store(0, Ordering::Relaxed);
                    fields.extend(measure_statements(&server, work, options.statement_rows)?);
                    let highest = peak.load(Ordering::Relaxed);
                    fields.push((
                        "statement_rss_mib_peak".to_owned(),
                        json!(mebibytes(highest)),
                    ));
                }
                if options.pending_rows > 0 {
                    peak.store(0, Ordering::Relaxed);
                    fields.extend(measure_pending(&server, options.pending_rows)?);
                    let highest = peak.load(Ordering::Relaxed);
                    fields.push(("pending_rss_mib_peak".to_owned(), json!(mebibytes(highest))));
                }
                if options.cleared_lines > 0 {
                    peak.store(0, Ordering::Relaxed);
                    fields.extend(measure_cleared(&server, options.cleared_lines)?);
                    let highest = peak.load(Ordering::Relaxed);
                    fields.push(("cleared_rss_mib_peak".to_owned(), json!(mebibytes(highest))));
                }
                if options.reconcile {
                    peak.store(0, Ordering::Relaxed);
                    fields.extend(measure_reconciled(&server)?);
                    let highest = peak.load(Ordering::Relaxed);
                    fields.push((
                        "reconciled_rss_mib_peak".to_owned(),
                        json!(mebibytes(highest)),
                    ));
                }
                if options.history {
                    peak.store(0, Ordering::Relaxed);
                    fields.extend(measure_history(&server)?);
                    let highest = peak.load(Ordering::Relaxed);
                    fields.push(("history_rss_mib_peak".to_owned(), json!(mebibytes(highest))));
                    fields.push((
                        "rss_mib_after_history".to_owned(),
                        json!(mebibytes(resident_kibibytes(process_identifier))),
                    ));
                }
                if options.closed > 0 {
                    let (closing, at) = measure_closing(&server)?;
                    fields.extend(closing);
                    closed_at = Some(at);
                }
                Ok(fields)
            })();
            over.store(true, Ordering::Relaxed);
            measured
        });
        fields.extend(measured?);
        let books_bytes = fs::metadata(&books)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        fields.push(("books_mib".to_owned(), json!(mebibytes_of(books_bytes))));

        let stop_started = Instant::now();
        let code = node.stop(Duration::from_secs(600))?;
        fields.push((
            "stop_seconds".to_owned(),
            json!(round(stop_started.elapsed())),
        ));
        fields.push(("exit_code".to_owned(), json!(code)));
        if options.reconcile {
            // The reconciliation's records, as the books' file has them
            // once the node has stopped and written it.
            let written = fs::read_to_string(&books).map_err(|error| error.to_string())?;
            let records = written.matches("event \"openledger-reconciled\"").count();
            fields.push(("reconciliation_records".to_owned(), json!(records)));
            let undos = written
                .matches("event \"openledger-reconciliation-undone\"")
                .count();
            fields.push(("undo_records".to_owned(), json!(undos)));
        }
        if let (0, Some(at)) = (code, &closed_at) {
            // The entries a server apart wrote after the close, typed into
            // the file while the node is stopped.
            let mut written = fs::read_to_string(&books).map_err(|error| error.to_string())?;
            written.push_str(&apart_text(options.closed, at));
            fs::write(&books, written).map_err(|error| error.to_string())?;
        }
        if code == 0 {
            let restarted = Instant::now();
            let mut node = Node::start_logging(&options.binary, work, &key, "node-restarted.log")?;
            let log = work.join("node-restarted.log");
            wait_for(
                &mut node,
                port,
                &health,
                &key,
                &log,
                Duration::from_secs(600),
            )?;
            fields.push((
                "restart_boot_seconds".to_owned(),
                json!(round(restarted.elapsed())),
            ));
            fields.push((
                "rss_mib_restarted".to_owned(),
                json!(mebibytes(resident_kibibytes(node.child.id()))),
            ));
            let (lists, took) = server.timed(
                "{ stagedImports { waiting approved } statementUploads { id } }",
                json!({}),
            )?;
            let imports = lists["stagedImports"].as_array().map_or(0, Vec::len);
            fields.push(("restarted_imports_listed".to_owned(), json!(imports)));
            fields.push(("restarted_lists_seconds".to_owned(), json!(round(took))));
            if closed_at.is_some() {
                fields.extend(measure_exceptions(&server, options.closed)?);
            }
            let code = node.stop(Duration::from_secs(600))?;
            fields.push(("restarted_exit_code".to_owned(), json!(code)));
        }
        let shown: Vec<(&str, Value)> = fields
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone()))
            .collect();
        println!("{}", python_json(&shown));
        if code == 0 {
            Ok(())
        } else {
            Err(format!(
                "gl-node exited {code}; see {}/node.log",
                work.display()
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bug-catch: an option read as another, or a default changed unsaid.
    #[test]
    fn options_parse_as_the_usage_says() {
        let given =
            "--entries 7 --existing 3 --statement-rows 9 --pending-rows 5 --cleared-lines 4";
        let given: Vec<String> = given.split(' ').map(str::to_owned).collect();
        let options = parse(&given).expect("options");
        assert_eq!(
            (options.entries, options.existing, options.statement_rows),
            (7, 3, 9)
        );
        assert_eq!(options.pending_rows, 5);
        assert_eq!(options.cleared_lines, 4);
        assert!(!options.reconcile);
        let mut reconciling = given.clone();
        reconciling.push("--reconcile".to_owned());
        assert!(parse(&reconciling).expect("options").reconcile);
        assert!(parse(&["--reconcile".to_owned()]).is_err());
        assert!(!parse(&reconciling).expect("options").history);
        let mut with_history = reconciling.clone();
        with_history.push("--history".to_owned());
        assert!(parse(&with_history).is_err(), "fewer than 2,000 lines");
        let enough = "--cleared-lines 2000 --reconcile --history";
        let enough: Vec<String> = enough.split(' ').map(str::to_owned).collect();
        assert!(parse(&enough).expect("options").history);
        let mut history_alone = given.clone();
        history_alone.push("--history".to_owned());
        assert!(parse(&history_alone).is_err());
        let too_many = "--cleared-lines 20001 --reconcile";
        let too_many: Vec<String> = too_many.split(' ').map(str::to_owned).collect();
        assert!(parse(&too_many).is_err());
        assert_eq!(parse(&[]).expect("defaults").cleared_lines, 0);
        assert_eq!(parse(&[]).expect("defaults").pending_rows, 0);
        assert_eq!(parse(&[]).expect("defaults").closed, 0);
        let closing = ["--closed".to_owned(), "6".to_owned()];
        assert_eq!(parse(&closing).expect("options").closed, 6);
        let defaults = parse(&[]).expect("defaults");
        assert_eq!(
            (defaults.entries, defaults.existing, defaults.statement_rows),
            (50_000, 0, 0)
        );
        assert!(parse(&["--entries".to_owned()]).is_err());
        assert!(parse(&["--nothing".to_owned()]).is_err());
    }

    /// Bug-catch: an import's text with fewer entries than asked for, or two
    /// statement rows alike, which the node would take for one; or entries
    /// typed apart (023) alike, or one without its time.
    #[test]
    fn the_import_and_the_rows_are_as_many_as_asked_for() {
        let text = import_text(250, 4);
        assert_eq!(text.matches(" * \"Vendor").count(), 250);
        let rows: std::collections::HashSet<String> = (0..20_000)
            .map(|index| statement_row(index).to_string())
            .collect();
        assert_eq!(rows.len(), 20_000);
        // 023: the entries typed apart, each its own, each with the time.
        let apart = apart_text(5_000, "2026-12-30T10:00:00Z");
        let apart: std::collections::HashSet<&str> = apart.split("\n\n").collect();
        assert_eq!(apart.len(), 5_000);
        assert!(apart
            .iter()
            .all(|entry| entry.contains("  entered-at: \"2026-12-30T10:00:00Z\"")));
        let pending: std::collections::HashSet<String> = (0..20_000)
            .map(|index| pending_row(index).to_string())
            .collect();
        assert_eq!(pending.len(), 20_000);
        // Row 3 is alike entry 21 of the books `book` types.
        let third = pending_row(3);
        assert_eq!(third["date"], "2025-10-22");
        assert_eq!(third["amount"], "-22.21");
        assert!(book(22).contains(
            "2025-10-22 * \"Supplier 21\" \"Invoice 21\"\n  Expenses:Supplies  22.21 USD"
        ));
    }

    /// Bug-catch: an entry of many lines that doesn't balance, which the node
    /// would refuse, or one past the thousand lines an entry may have, or on a
    /// day the typed books have entries on, whose rows would be read with it.
    #[test]
    fn the_entry_of_many_lines_is_one_the_node_takes() {
        let many = many_lines_entry();
        let lines = many["postings"].as_array().expect("lines");
        assert_eq!(lines.len(), 1_000);
        let hundredths: i64 = lines[..999]
            .iter()
            .filter_map(|line| line["amount"]["number"].as_str())
            .map(|number| {
                number
                    .replace(['-', '.'], "")
                    .parse::<i64>()
                    .expect("a number")
            })
            .sum();
        assert_eq!(hundredths, 499_500);
        assert_eq!(lines[999]["amount"]["number"], "4995.00");
        assert_eq!(many["date"], "2025-12-30");
        assert!(!book(400).contains("2025-12-30"));
    }
}
