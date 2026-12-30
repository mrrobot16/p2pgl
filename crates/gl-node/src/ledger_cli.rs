//! `gl-node ledger add | list | remove | restart`
//! (`docs/build-log/003-multi-ledger-node`, step 4), and a company's books
//! started over and its archives (015 unit 5): a thin client of the node
//! endpoint (`crate::ledger_admin`) for the operator at the node's own
//! machine, as `gl-node user` is of the admin API — the node judges every
//! change, the CLI holds no rules of its own.

use std::io::{IsTerminal as _, Write as _};
use std::time::Duration;

use serde_json::{json, Value};

use crate::user_cli::{exchange, graphql_errors, ExchangeLimits, OperatorTarget};

/// The usage line for `gl-node ledger`.
pub const USAGE: &str = "Usage:
  gl-node ledger add NAME [--settings FILE | --new-mesh FROM-TO] [--label TEXT]
      (FILE is the ledger's ledger.json; --new-mesh: a mesh of its own, signing
      and P2P on, on a free UDP port in FROM-TO; neither: a ledger of its own,
      with no mesh; TEXT: the company's display label, such as \"Acme Plumbing LLC\")
  gl-node ledger list
  gl-node ledger restart NAME
      (picks up an edited ledger.json)
  gl-node ledger remove NAME
      (stops it and moves its folder to ledgersDir/.removed/; nothing is deleted)
  gl-node ledger invite NAME --address HOST
      (an invitation to NAME's mesh for a second server; HOST is how other
      servers reach this one: its domain or IP address)
  gl-node ledger join INVITATION --address HOST --new-mesh FROM-TO
      (on the new server: joins the company, prints the reply to accept)
  gl-node ledger accept REPLY
      (on every server already in the company's mesh: the new one joins its peers)
  INVITATION or REPLY as - is read from stdin, so it is on no command line
  gl-node ledger start-over NAME --keep WHAT [--remove-banks] [--confirm NAME]
      (NAME's books archived, and NAME on empty ones; its people stay. WHAT:
      clean-slate         no accounts
      keep-accounts       the accounts open now
      fetch-again         the accounts and the banks, their history fetched again
      drop-bank-accounts  the accounts, but those a bank is connected to
      all but fetch-again remove NAME's bank connections, at Plaid, for good:
      only with --remove-banks)
  gl-node ledger archives NAME
  gl-node ledger restore NAME ARCHIVE [--confirm NAME]
      (puts an archive's books back; the current ones are archived first)
  gl-node ledger archive-file NAME ARCHIVE [--clean]
      (the archive's .bean, as stored, on stdout; --clean: a clean Beancount file)
  gl-node ledger delete-archive NAME ARCHIVE [--confirm NAME]
      (for good)
  start-over, restore and delete-archive ask for the company's name on a
  terminal; --confirm NAME gives it without one";

/// The node endpoint's path.
pub const NODE_PATH: &str = "/node/graphql";

/// One `gl-node ledger` command, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerCommand {
    Add {
        name: String,
        settings: Option<String>,
        /// `--new-mesh FROM-TO`: the node composes the settings.
        new_mesh: Option<String>,
        /// `--label TEXT`: the company's display label (011 unit 2).
        label: Option<String>,
    },
    List,
    Remove {
        name: String,
    },
    Restart {
        name: String,
    },
    Invite {
        name: String,
        address: String,
    },
    Join {
        invitation: String,
        address: String,
        new_mesh: String,
    },
    Accept {
        reply: String,
    },
    StartOver {
        name: String,
        /// The node's name for what the company keeps ([`KEEP_OPTIONS`]).
        keep: &'static str,
        remove_banks: bool,
        /// The company's name, typed again: `--confirm`, or on the terminal
        /// ([`confirmed`]).
        confirm: Option<String>,
    },
    Archives {
        name: String,
    },
    Restore {
        name: String,
        archive: String,
        confirm: Option<String>,
    },
    ArchiveFile {
        name: String,
        archive: String,
        clean: bool,
    },
    DeleteArchive {
        name: String,
        archive: String,
        confirm: Option<String>,
    },
}

/// What `--keep` takes, with the node's name for it (`StartOverKeep`).
const KEEP_OPTIONS: [(&str, &str); 4] = [
    ("clean-slate", "CLEAN_SLATE"),
    ("keep-accounts", "KEEP_ACCOUNTS"),
    ("fetch-again", "FETCH_AGAIN"),
    ("drop-bank-accounts", "DROP_BANK_ACCOUNTS"),
];

/// Parse the arguments after `gl-node ledger`; `read` reads a `--settings`
/// file.
pub fn parse(
    arguments: &[String],
    read: impl Fn(&str) -> Result<String, String>,
) -> Result<LedgerCommand, String> {
    let (command, rest) = arguments.split_first().ok_or("no ledger command given")?;
    let mut positional = Vec::new();
    let mut settings = None;
    let mut new_mesh = None;
    let mut address = None;
    let mut label = None;
    let mut keep = None;
    let mut confirm = None;
    let mut remove_banks = false;
    let mut clean = false;
    let mut rest = rest.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--settings" => {
                let file = rest.next().ok_or("--settings needs a file")?;
                if settings.replace(file.clone()).is_some() {
                    return Err("--settings given twice".to_owned());
                }
            }
            "--new-mesh" => {
                let ports = rest.next().ok_or("--new-mesh needs FROM-TO")?;
                if new_mesh.replace(ports.clone()).is_some() {
                    return Err("--new-mesh given twice".to_owned());
                }
            }
            "--address" => {
                let host = rest.next().ok_or("--address needs a HOST")?;
                if address.replace(host.clone()).is_some() {
                    return Err("--address given twice".to_owned());
                }
            }
            "--label" => {
                let text = rest.next().ok_or("--label needs a TEXT")?;
                if label.replace(text.clone()).is_some() {
                    return Err("--label given twice".to_owned());
                }
            }
            "--keep" => {
                let what = rest.next().ok_or("--keep needs WHAT")?;
                let (_, option) = KEEP_OPTIONS
                    .iter()
                    .find(|(option, _)| option == what)
                    .ok_or_else(|| {
                        format!(
                            "--keep takes {}, not {what:?}",
                            KEEP_OPTIONS.map(|(option, _)| option).join(", ")
                        )
                    })?;
                if keep.replace(*option).is_some() {
                    return Err("--keep given twice".to_owned());
                }
            }
            "--confirm" => {
                let typed = rest.next().ok_or("--confirm needs the company's NAME")?;
                if confirm.replace(typed.clone()).is_some() {
                    return Err("--confirm given twice".to_owned());
                }
            }
            "--remove-banks" => remove_banks = true,
            "--clean" => clean = true,
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            other => positional.push(other.to_owned()),
        }
    }
    if settings.is_some() && command != "add" {
        return Err(format!("--settings does not apply to `ledger {command}`"));
    }
    if new_mesh.is_some() && command != "add" && command != "join" {
        return Err(format!("--new-mesh does not apply to `ledger {command}`"));
    }
    if address.is_some() && command != "invite" && command != "join" {
        return Err(format!("--address does not apply to `ledger {command}`"));
    }
    if label.is_some() && command != "add" {
        return Err(format!("--label does not apply to `ledger {command}`"));
    }
    if keep.is_some() && command != "start-over" {
        return Err(format!("--keep does not apply to `ledger {command}`"));
    }
    if remove_banks && command != "start-over" {
        return Err(format!(
            "--remove-banks does not apply to `ledger {command}`"
        ));
    }
    if confirm.is_some() && !["start-over", "restore", "delete-archive"].contains(&command.as_str())
    {
        return Err(format!("--confirm does not apply to `ledger {command}`"));
    }
    if remove_banks && keep == Some("FETCH_AGAIN") {
        return Err("--keep fetch-again keeps the banks: leave out --remove-banks".to_owned());
    }
    if clean && command != "archive-file" {
        return Err(format!("--clean does not apply to `ledger {command}`"));
    }
    if settings.is_some() && new_mesh.is_some() {
        return Err("give --settings or --new-mesh, not both".to_owned());
    }
    let one_name = |positional: Vec<String>| -> Result<String, String> {
        match <[String; 1]>::try_from(positional) {
            Ok([name]) => Ok(name),
            Err(_) => Err(format!("`ledger {command}` takes one NAME")),
        }
    };
    let name_and_archive = |positional: Vec<String>| -> Result<(String, String), String> {
        match <[String; 2]>::try_from(positional) {
            Ok([name, archive]) => Ok((name, archive)),
            Err(_) => Err(format!("`ledger {command}` takes a NAME and an ARCHIVE")),
        }
    };
    match command.as_str() {
        "add" => Ok(LedgerCommand::Add {
            name: one_name(positional)?,
            settings: settings.map(|file| read(&file)).transpose()?,
            new_mesh,
            label,
        }),
        "list" if positional.is_empty() => Ok(LedgerCommand::List),
        "list" => Err("`ledger list` takes no arguments".to_owned()),
        "remove" => Ok(LedgerCommand::Remove {
            name: one_name(positional)?,
        }),
        "restart" => Ok(LedgerCommand::Restart {
            name: one_name(positional)?,
        }),
        "invite" => Ok(LedgerCommand::Invite {
            name: one_name(positional)?,
            address: address.ok_or("`ledger invite` needs --address HOST")?,
        }),
        "join" => Ok(LedgerCommand::Join {
            invitation: one_name(positional)
                .map_err(|_| "`ledger join` takes one INVITATION".to_owned())?,
            address: address.ok_or("`ledger join` needs --address HOST")?,
            new_mesh: new_mesh.ok_or("`ledger join` needs --new-mesh FROM-TO")?,
        }),
        "accept" => Ok(LedgerCommand::Accept {
            reply: one_name(positional)
                .map_err(|_| "`ledger accept` takes one REPLY".to_owned())?,
        }),
        "start-over" => Ok(LedgerCommand::StartOver {
            name: one_name(positional)?,
            keep: keep.ok_or("`ledger start-over` needs --keep WHAT")?,
            remove_banks,
            confirm,
        }),
        "archives" => Ok(LedgerCommand::Archives {
            name: one_name(positional)?,
        }),
        "restore" => {
            let (name, archive) = name_and_archive(positional)?;
            Ok(LedgerCommand::Restore {
                name,
                archive,
                confirm,
            })
        }
        "archive-file" => {
            let (name, archive) = name_and_archive(positional)?;
            Ok(LedgerCommand::ArchiveFile {
                name,
                archive,
                clean,
            })
        }
        "delete-archive" => {
            let (name, archive) = name_and_archive(positional)?;
            Ok(LedgerCommand::DeleteArchive {
                name,
                archive,
                confirm,
            })
        }
        other => Err(format!("unknown ledger command {other:?}")),
    }
}

/// The GraphQL request body for `command`.
fn request_body(command: &LedgerCommand) -> Value {
    const LEDGER: &str = "name served reason nodeId listenPort";
    match command {
        LedgerCommand::Add {
            name,
            settings,
            new_mesh,
            label,
        } => {
            // `newMeshPorts` and `label` only when asked for, so a plain add
            // still works against a node from before them.
            let (mut parameters, mut arguments, mut variables) = match new_mesh {
                Some(ports) => (
                    "$name: String!, $newMesh: String".to_owned(),
                    "name: $name, newMeshPorts: $newMesh".to_owned(),
                    json!({ "name": name, "newMesh": ports }),
                ),
                None => (
                    "$name: String!, $settings: String".to_owned(),
                    "name: $name, settings: $settings".to_owned(),
                    json!({ "name": name, "settings": settings }),
                ),
            };
            let mut selection = LEDGER.to_owned();
            if let Some(label) = label {
                parameters.push_str(", $label: String");
                arguments.push_str(", label: $label");
                variables["label"] = json!(label);
                selection.push_str(" label");
            }
            json!({
                "query": format!("mutation({parameters}) {{ addLedger({arguments}) {{ {selection} }} }}"),
                "variables": variables,
            })
        }
        LedgerCommand::List => json!({ "query": format!("{{ ledgers {{ {LEDGER} label }} }}") }),
        LedgerCommand::Remove { name } => json!({
            "query": "mutation($name: String!) { removeLedger(name: $name) { name movedTo } }",
            "variables": { "name": name },
        }),
        LedgerCommand::Restart { name } => json!({
            "query": format!("mutation($name: String!) {{ restartLedger(name: $name) {{ {LEDGER} }} }}"),
            "variables": { "name": name },
        }),
        LedgerCommand::Invite { name, address } => json!({
            "query": "mutation($name: String!, $address: String!) { inviteLedger(name: $name, address: $address) }",
            "variables": { "name": name, "address": address },
        }),
        LedgerCommand::Join {
            invitation,
            address,
            new_mesh,
        } => json!({
            "query": format!("mutation($invitation: String!, $address: String!, $ports: String!) {{ joinLedger(invitation: $invitation, address: $address, newMeshPorts: $ports) {{ reply trusts ledger {{ {LEDGER} }} }} }}"),
            "variables": { "invitation": invitation, "address": address, "ports": new_mesh },
        }),
        LedgerCommand::Accept { reply } => json!({
            "query": format!("mutation($reply: String!) {{ acceptLedger(reply: $reply) {{ nodeId address ledger {{ {LEDGER} }} }} }}"),
            "variables": { "reply": reply },
        }),
        LedgerCommand::StartOver {
            name,
            keep,
            remove_banks,
            confirm,
        } => json!({
            "query": format!("mutation($name: String!, $keep: StartOverKeep!, $confirm: String!, $removeBanks: Boolean!) {{ startLedgerOver(name: $name, keep: $keep, confirmName: $confirm, removeBanks: $removeBanks) {{ ledger {{ {LEDGER} }} archive {{ id }} people accounts removedBanks }} }}"),
            "variables": { "name": name, "keep": keep, "confirm": confirm, "removeBanks": remove_banks },
        }),
        LedgerCommand::Archives { name } => json!({
            "query": "query($name: String!) { ledgerArchives(name: $name) { id by entries accounts people banks bytes } }",
            "variables": { "name": name },
        }),
        LedgerCommand::Restore {
            name,
            archive,
            confirm,
        } => json!({
            "query": format!("mutation($name: String!, $archive: String!, $confirm: String!) {{ restoreLedgerArchive(name: $name, archive: $archive, confirmName: $confirm) {{ ledger {{ {LEDGER} }} archive {{ id }} people }} }}"),
            "variables": { "name": name, "archive": archive, "confirm": confirm },
        }),
        LedgerCommand::ArchiveFile {
            name,
            archive,
            clean,
        } => json!({
            "query": "query($name: String!, $archive: String!, $form: ArchiveFileForm!) { ledgerArchiveFile(name: $name, archive: $archive, form: $form) }",
            "variables": { "name": name, "archive": archive, "form": if *clean { "CLEAN" } else { "AS_STORED" } },
        }),
        LedgerCommand::DeleteArchive {
            name,
            archive,
            confirm,
        } => json!({
            "query": "mutation($name: String!, $archive: String!, $confirm: String!) { deleteLedgerArchive(name: $name, archive: $archive, confirmName: $confirm) { id } }",
            "variables": { "name": name, "archive": archive, "confirm": confirm },
        }),
    }
}

/// `bytes` as a person reads a file's size.
fn readable_size(bytes: f64) -> String {
    let mut size = bytes;
    for unit in ["B", "KiB", "MiB"] {
        if size < 1024.0 {
            return if unit == "B" {
                format!("{size:.0} {unit}")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    format!("{size:.1} GiB")
}

/// The paths `name` is served at.
fn served_at(name: &str) -> String {
    format!("/ledgers/{name}/graphql")
}

/// What to print for `command`'s answer `data`.
fn render(command: &LedgerCommand, data: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
    let node_identifier = |ledger: &Value| match ledger["nodeId"].as_str() {
        Some(identifier) => identifier.to_owned(),
        None => "none (it neither signs nor replicates)".to_owned(),
    };
    let port_line = |ledger: &Value| {
        ledger["listenPort"]
            .as_u64()
            .map_or(String::new(), |port| format!("  UDP port:  {port}\n"))
    };
    match command {
        LedgerCommand::Add { name, label, .. } => {
            let added = &data["addLedger"];
            let mut out = format!(
                "Added ledger {name}, served at {}.\n  node id:  {}\n",
                served_at(name),
                node_identifier(added)
            );
            if let Some(port) = added["listenPort"].as_u64() {
                out.push_str(&format!("  UDP port: {port}\n"));
            }
            match (label, added["label"].as_str()) {
                (Some(_), Some(set)) => out.push_str(&format!("  label:    {set}\n")),
                (Some(_), None) => out
                    .push_str("  label:    not set (the node logged why); set it with setLabel\n"),
                (None, _) => {}
            }
            if added["nodeId"].is_string() {
                out.push_str(
                    "\nGive the node id to the other nodes of this ledger's mesh, for their \
                     p2p.bootstrapEndpointIds.",
                );
            }
            out.push_str(&format!(
                "\nAdd people with `gl-node user --ledger {name} add …` (on a server set up \
                 by the installer: `openledger person add {name} …`).\n"
            ));
            out
        }
        LedgerCommand::List => {
            let ledgers = data["ledgers"].as_array().cloned().unwrap_or_default();
            if ledgers.is_empty() {
                return "This node holds no ledgers.\n".to_owned();
            }
            let mut out = format!("{:<40}  {:<10}  {:<5}  NODE ID\n", "NAME", "STATE", "PORT");
            for ledger in &ledgers {
                let served = ledger["served"].as_bool() == Some(true);
                let port = ledger["listenPort"]
                    .as_u64()
                    .map_or("-".to_owned(), |port| port.to_string());
                out.push_str(&format!(
                    "{:<40}  {:<10}  {:<5}  {}\n",
                    text(&ledger["name"]),
                    if served { "served" } else { "not served" },
                    port,
                    ledger["nodeId"].as_str().unwrap_or("-"),
                ));
                if !served {
                    out.push_str(&format!("    why: {}\n", text(&ledger["reason"])));
                }
                if let Some(label) = ledger["label"].as_str() {
                    out.push_str(&format!("    label: {label}\n"));
                }
            }
            out
        }
        LedgerCommand::Remove { name } => match data["removeLedger"]["movedTo"].as_str() {
            Some(moved) => format!(
                "Removed ledger {name}: stopped, its journal folded in, and its folder moved to \
                 {moved}. Nothing was deleted; to serve it again, move the folder back and \
                 restart it.\n"
            ),
            None => format!("Removed ledger {name}: stopped; it had no folder to move.\n"),
        },
        LedgerCommand::Restart { name } => {
            format!("Restarted ledger {name}, served at {}.\n", served_at(name))
        }
        LedgerCommand::Invite { name, .. } => format!(
            "The invitation to {name}'s mesh (one line). It holds the mesh's join credential: \
             keep it like a password, and hand it over on a channel you trust.\n\n{}\n\n\
             On the new server: join with it (`gl-node ledger join - --address <that server> \
             --new-mesh FROM-TO`, the line on stdin, or `openledger join`), then accept its reply \
             here and on every other server already serving {name}.\n",
            text(&data["inviteLedger"])
        ),
        LedgerCommand::Join { .. } => {
            let joined = &data["joinLedger"];
            let ledger = &joined["ledger"];
            let name = text(&ledger["name"]);
            let trusts: Vec<String> = joined["trusts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|identifier| {
                    identifier
                        .as_str()
                        .map(|identifier| format!("  {identifier}\n"))
                })
                .collect();
            format!(
                "Joined {name}, served at {}.\n  node id:  {}\n  UDP port: {}\n\n\
                 It trusts, for {name}, these servers' node ids (the inviter first) — compare \
                 them with theirs (`gl-node ledger list` there):\n{}\n\
                 The reply (one line), for EVERY one of those servers to accept:\n\n{}\n\n\
                 On each: `gl-node ledger accept <reply>` (or `openledger accept`). A server that \
                 has not accepted it takes no records from this one.\n",
                served_at(&name),
                node_identifier(ledger),
                ledger["listenPort"]
                    .as_u64()
                    .map_or("-".to_owned(), |port| port.to_string()),
                trusts.concat(),
                text(&joined["reply"]),
            )
        }
        LedgerCommand::Accept { .. } => {
            let accepted = &data["acceptLedger"];
            format!(
                "Accepted: {} now replicates with node {} at {}, and restarted with it.\n\
                 Compare that node id with the one the joining server printed.\n",
                text(&accepted["ledger"]["name"]),
                text(&accepted["nodeId"]),
                text(&accepted["address"]),
            )
        }
        LedgerCommand::StartOver { name, keep, .. } => {
            let started = &data["startLedgerOver"];
            let ledger = &started["ledger"];
            let mut out = format!(
                "Started {name} over, served at {}.\n  old books: archived as {}\n  \
                 people:    {} kept, each with the same key\n  accounts:  {} kept\n  \
                 node id:   {}\n{}",
                served_at(name),
                text(&started["archive"]["id"]),
                started["people"],
                started["accounts"],
                node_identifier(ledger),
                port_line(ledger),
            );
            let removed: Vec<&str> = started["removedBanks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !removed.is_empty() {
                out.push_str(&format!(
                    "  banks:     removed at Plaid, for good: {}\n",
                    removed.join(", ")
                ));
            }
            if *keep == "FETCH_AGAIN" {
                out.push_str(
                    "  banks:     kept; their transactions are being fetched again, into the \
                     bank inbox\n",
                );
            }
            out.push_str(&format!(
                "\nAny other server of {name} stays on the old books, apart from these. To bring \
                 one into the new books, remove {name} there (`gl-node ledger remove {name}`, or \
                 `openledger company remove {name}`; nothing is deleted), then invite it again.\n\
                 To put the old books back: `gl-node ledger restore {name} {}` (or `openledger \
                 company restore …`).\n",
                text(&started["archive"]["id"]),
            ));
            out
        }
        LedgerCommand::Archives { name } => {
            let archives = data["ledgerArchives"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if archives.is_empty() {
                return format!("{name} has no archives.\n");
            }
            let mut out = format!(
                "{:<38}  {:>8}  {:>8}  {:>6}  {:>5}  {:>10}  BY\n",
                "ARCHIVE", "ENTRIES", "ACCOUNTS", "PEOPLE", "BANKS", "SIZE"
            );
            // A count the node couldn't read is a dash.
            let count = |value: &Value| {
                value
                    .as_u64()
                    .map_or("-".to_owned(), |count| count.to_string())
            };
            for archive in &archives {
                out.push_str(&format!(
                    "{:<38}  {:>8}  {:>8}  {:>6}  {:>5}  {:>10}  {}\n",
                    text(&archive["id"]),
                    count(&archive["entries"]),
                    count(&archive["accounts"]),
                    count(&archive["people"]),
                    count(&archive["banks"]),
                    readable_size(archive["bytes"].as_f64().unwrap_or(0.0)),
                    archive["by"].as_str().unwrap_or("-"),
                ));
            }
            out
        }
        LedgerCommand::Restore { name, archive, .. } => {
            let restored = &data["restoreLedgerArchive"];
            let ledger = &restored["ledger"];
            format!(
                "Put {name}'s books from {archive} back, served at {}.\n  \
                 replaced:  archived as {}\n  people:    {}, the same as before the restore\n  \
                 node id:   {}\n{}\n\
                 Any other server of {name} that stayed on these books syncs with this one again \
                 on its own.\n",
                served_at(name),
                text(&restored["archive"]["id"]),
                restored["people"],
                node_identifier(ledger),
                port_line(ledger),
            )
        }
        LedgerCommand::ArchiveFile { .. } => text(&data["ledgerArchiveFile"]),
        LedgerCommand::DeleteArchive { name, archive, .. } => {
            format!("Deleted {name}'s archive {archive}, for good.\n")
        }
    }
}

/// `command` with the company's name typed again, where the node wants it:
/// given with `--confirm`, or asked for with `ask` when there is a
/// `terminal` to type it on. The node compares it with the name.
fn confirmed(
    mut command: LedgerCommand,
    terminal: bool,
    ask: impl FnOnce(&str) -> Result<String, String>,
) -> Result<LedgerCommand, String> {
    let (confirm, what) = match &mut command {
        LedgerCommand::StartOver {
            name,
            remove_banks,
            confirm,
            ..
        } => (
            confirm,
            format!(
                "{name}'s books go into an archive, and {name} starts over on empty ones. Its \
                 other servers, if any, stay on the old books.{}",
                if *remove_banks {
                    " Its bank connections are removed at Plaid, for good: restoring the archive \
                     does not bring them back."
                } else {
                    ""
                }
            ),
        ),
        LedgerCommand::Restore {
            name,
            archive,
            confirm,
        } => (
            confirm,
            format!(
                "{name}'s books are replaced by those in {archive}; the ones it has now go into \
                 an archive."
            ),
        ),
        LedgerCommand::DeleteArchive {
            name,
            archive,
            confirm,
        } => (
            confirm,
            format!("{name}'s archive {archive} is deleted, for good."),
        ),
        _ => return Ok(command),
    };
    if confirm.is_none() {
        if !terminal {
            return Err(
                "there is no terminal to type the company's name on: give it with --confirm NAME"
                    .to_owned(),
            );
        }
        *confirm = Some(ask(&format!("{what}\nType the company's name to go on: "))?);
    }
    Ok(command)
}

/// The line typed after `question`, asked on stderr.
fn ask_on_terminal(question: &str) -> Result<String, String> {
    eprint!("{question}");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|error| format!("reading the name: {error}"))?;
    Ok(line.trim().to_owned())
}

/// How long `command` waits for its answer, and how much of it it reads. An
/// archive's file is as long as its books. A start-over removes each bank at
/// Plaid and a restore reads whole books, so both outlast the node's own
/// limit on a request: its answer then says the work may still be running.
fn limits(command: &LedgerCommand) -> ExchangeLimits {
    let usual = ExchangeLimits::default();
    let past_the_node = Duration::from_secs(crate::config::MAXIMUM_HTTP_TIMEOUT_SECONDS + 10);
    match command {
        LedgerCommand::ArchiveFile { .. } => ExchangeLimits {
            wait: past_the_node,
            bytes: u64::MAX,
        },
        LedgerCommand::StartOver { .. }
        | LedgerCommand::Archives { .. }
        | LedgerCommand::Restore { .. }
        | LedgerCommand::DeleteArchive { .. } => ExchangeLimits {
            wait: past_the_node,
            ..usual
        },
        _ => usual,
    }
}

/// The node's refusal of `command` in `answer`, if it is one, with what it
/// means on this command line.
fn refusal_of(command: &LedgerCommand, answer: &Value) -> Option<String> {
    let errors = graphql_errors(answer)?;
    Some(explained(command, errors, banks_removable(answer)))
}

/// Whether `answer` refuses with bank connections that `--remove-banks`
/// would remove: `BANKS_CONNECTED` naming them in `extensions.banks`, without
/// `extensions.plaidOff` (024), whatever its message's words.
fn banks_removable(answer: &Value) -> bool {
    answer["errors"].as_array().is_some_and(|errors| {
        errors.iter().any(|error| {
            let extensions = &error["extensions"];
            extensions["code"] == "BANKS_CONNECTED"
                && extensions["banks"].is_array()
                && extensions["plaidOff"] != true
        })
    })
}

/// The node's refusal `error` of `command`, with what it means on this
/// command line; `removable_banks`, from [`banks_removable`]. The
/// `--remove-banks` hint comes only to a start-over run without it: one run
/// with it can still be refused for banks, by one connected meanwhile, and
/// the hint would explain words its message doesn't hold.
fn explained(command: &LedgerCommand, error: String, removable_banks: bool) -> String {
    match command {
        LedgerCommand::StartOver { name, .. }
        | LedgerCommand::Restore { name, .. }
        | LedgerCommand::DeleteArchive { name, .. }
            if error.contains("(REQUEST_TIMEOUT)") =>
        {
            format!(
                "{error}\nThe node goes on with it. `gl-node ledger archives {name}` answers once \
                 it is done, and shows whether it went through; if it didn't, the node's log says \
                 why. Look before running it again."
            )
        }
        LedgerCommand::Archives { name } if error.contains("(REQUEST_TIMEOUT)") => format!(
            "{error}\nNothing changes by listing. The list waits for a start-over or a restore \
             under way on this node: ask for {name}'s again in a minute."
        ),
        LedgerCommand::StartOver {
            remove_banks: false,
            ..
        } if removable_banks => format!(
            "{error}\nHere, removeBanks: true is --remove-banks, and FETCH_AGAIN is --keep \
             fetch-again."
        ),
        LedgerCommand::StartOver { name, .. }
        | LedgerCommand::Restore { name, .. }
        | LedgerCommand::DeleteArchive { name, .. }
            if error.contains("restartLedger") =>
        {
            format!(
                "{error}\nHere, restartLedger is `gl-node ledger restart {name}` (or `openledger \
                 company restart {name}`)."
            )
        }
        _ => error,
    }
}

/// An invitation or a reply given as `-` read from stdin, one line: so it
/// is on no command line (`ps`) and in no shell history.
fn lines_from_stdin(command: LedgerCommand) -> Result<LedgerCommand, String> {
    let line = || -> Result<String, String> {
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|error| format!("reading the line from stdin: {error}"))?;
        Ok(line.trim().to_owned())
    };
    Ok(match command {
        LedgerCommand::Join {
            invitation,
            address,
            new_mesh,
        } if invitation == "-" => LedgerCommand::Join {
            invitation: line()?,
            address,
            new_mesh,
        },
        LedgerCommand::Accept { reply } if reply == "-" => LedgerCommand::Accept { reply: line()? },
        other => other,
    })
}

/// Run `command` against the node at `host:port`: what to print, or why not.
pub fn execute(
    host: &str,
    port: u16,
    api_key: Option<&str>,
    command: &LedgerCommand,
) -> Result<String, String> {
    let answer = exchange(
        host,
        port,
        NODE_PATH,
        api_key,
        &request_body(command),
        limits(command),
    )?;
    if let Some(refusal) = refusal_of(command, &answer) {
        return Err(refusal);
    }
    Ok(render(command, &answer["data"]))
}

/// `gl-node ledger …`: parse, find the node and its operator key, run, exit.
pub fn run(arguments: &[String]) -> ! {
    let read = |file: &str| {
        std::fs::read_to_string(file).map_err(|error| format!("--settings {file}: {error}"))
    };
    let terminal = std::io::stdin().is_terminal();
    let command = match parse(arguments, read)
        .and_then(lines_from_stdin)
        .and_then(|command| confirmed(command, terminal, ask_on_terminal))
    {
        Ok(command) => command,
        Err(error) => {
            eprintln!("ledger: {error}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let node = match OperatorTarget::from_configuration() {
        Ok(node) => node,
        Err(error) => {
            eprintln!("ledger: {error}");
            std::process::exit(1);
        }
    };
    match execute(&node.host, node.port, node.api_key(), &command) {
        // An archive's file may be going to a disk that fills up: a cut file
        // must not look like a whole one.
        Ok(output) => {
            let mut stdout = std::io::stdout().lock();
            if let Err(error) = stdout
                .write_all(output.as_bytes())
                .and_then(|()| stdout.flush())
            {
                eprintln!("ledger: writing the output: {error}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("ledger: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{confirmed, parse, LedgerCommand};

    fn arguments(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    fn no_file(file: &str) -> Result<String, String> {
        Err(format!("no file {file}"))
    }

    /// `gl-node ledger` parses as its usage says, and refuses the rest.
    ///
    /// Bug-catch: take `--settings` on `remove` and an operator believes the
    /// settings did something.
    #[test]
    fn ledger_commands_parse_as_the_usage_says() {
        let read = |file: &str| Ok(format!("contents of {file}"));
        assert_eq!(
            parse(&arguments("add acme --settings acme.json"), read),
            Ok(LedgerCommand::Add {
                name: "acme".into(),
                settings: Some("contents of acme.json".into()),
                new_mesh: None,
                label: None,
            })
        );
        assert_eq!(
            parse(&arguments("add acme"), no_file),
            Ok(LedgerCommand::Add {
                name: "acme".into(),
                settings: None,
                new_mesh: None,
                label: None,
            })
        );
        assert_eq!(
            parse(&arguments("invite acme --address a.example"), no_file),
            Ok(LedgerCommand::Invite {
                name: "acme".into(),
                address: "a.example".into(),
            })
        );
        assert_eq!(
            parse(
                &arguments("join LINE --address b.example --new-mesh 4433-4532"),
                no_file
            ),
            Ok(LedgerCommand::Join {
                invitation: "LINE".into(),
                address: "b.example".into(),
                new_mesh: "4433-4532".into(),
            })
        );
        assert_eq!(
            parse(&arguments("accept REPLY"), no_file),
            Ok(LedgerCommand::Accept {
                reply: "REPLY".into()
            })
        );
        assert_eq!(
            parse(&arguments("add acme --new-mesh 4433-4532"), no_file),
            Ok(LedgerCommand::Add {
                name: "acme".into(),
                settings: None,
                new_mesh: Some("4433-4532".into()),
                label: None,
            })
        );
        let with_label: Vec<String> = [
            "add",
            "acme",
            "--new-mesh",
            "4433-4532",
            "--label",
            "Acme Plumbing LLC",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            parse(&with_label, no_file),
            Ok(LedgerCommand::Add {
                name: "acme".into(),
                settings: None,
                new_mesh: Some("4433-4532".into()),
                label: Some("Acme Plumbing LLC".into()),
            }),
            "a label of several words, as one argument"
        );
        assert_eq!(parse(&arguments("list"), no_file), Ok(LedgerCommand::List));
        assert_eq!(
            parse(&arguments("remove acme"), no_file),
            Ok(LedgerCommand::Remove {
                name: "acme".into()
            })
        );
        assert_eq!(
            parse(&arguments("restart acme"), no_file),
            Ok(LedgerCommand::Restart {
                name: "acme".into()
            })
        );
        for refused in [
            "",
            "add",
            "add acme beta",
            "add acme --settings",
            "add acme --settings missing.json",
            "add acme --settings a --settings b",
            "list acme",
            "remove",
            "remove acme --settings acme.json",
            "restart acme --force",
            "add acme --new-mesh",
            "add acme --new-mesh 1-2 --settings acme.json",
            "remove acme --new-mesh 1-2",
            "invite acme",
            "invite acme --address",
            "invite acme --address a.example --new-mesh 1-2",
            "join LINE --address b.example",
            "join LINE --new-mesh 1-2",
            "join --address b.example --new-mesh 1-2",
            "accept",
            "accept REPLY --address b.example",
            "list --address b.example",
            "rename acme",
            "add acme --label",
            "add acme --label A --label B",
            "list --label A",
            "remove acme --label A",
        ] {
            assert!(parse(&arguments(refused), no_file).is_err(), "{refused:?}");
        }
    }

    /// 015 unit 5: the commands for a company's books and archives parse as
    /// the usage says, each option on its own command only.
    ///
    /// Bug-catch: SO-R45 (`--remove-banks` dropped on the way, so a start-over
    /// that should remove the banks is refused), SO-R46 (`--keep` taken for a
    /// neighbouring option) and SO-R53 (`--remove-banks` with an option that
    /// keeps the banks, so the question says they go and they don't).
    #[test]
    fn start_over_and_archive_commands_parse_as_the_usage_says() {
        for (option, keep) in [
            ("clean-slate", "CLEAN_SLATE"),
            ("keep-accounts", "KEEP_ACCOUNTS"),
            ("fetch-again", "FETCH_AGAIN"),
            ("drop-bank-accounts", "DROP_BANK_ACCOUNTS"),
        ] {
            assert_eq!(
                parse(
                    &arguments(&format!("start-over acme --keep {option}")),
                    no_file
                ),
                Ok(LedgerCommand::StartOver {
                    name: "acme".into(),
                    keep,
                    remove_banks: false,
                    confirm: None,
                })
            );
        }
        assert_eq!(
            parse(
                &arguments("start-over acme --keep clean-slate --remove-banks --confirm acme"),
                no_file
            ),
            Ok(LedgerCommand::StartOver {
                name: "acme".into(),
                keep: "CLEAN_SLATE",
                remove_banks: true,
                confirm: Some("acme".into()),
            })
        );
        for (line, removes) in [
            ("start-over acme --keep clean-slate --remove-banks", true),
            ("start-over acme --keep clean-slate", false),
        ] {
            let body = super::request_body(&parse(&arguments(line), no_file).expect("parses"));
            assert_eq!(body["variables"]["removeBanks"], removes, "{line}");
        }
        assert_eq!(
            parse(&arguments("archives acme"), no_file),
            Ok(LedgerCommand::Archives {
                name: "acme".into()
            })
        );
        assert_eq!(
            parse(&arguments("restore acme OLD --confirm acme"), no_file),
            Ok(LedgerCommand::Restore {
                name: "acme".into(),
                archive: "OLD".into(),
                confirm: Some("acme".into()),
            })
        );
        for (line, clean) in [
            ("archive-file acme OLD", false),
            ("archive-file acme OLD --clean", true),
        ] {
            assert_eq!(
                parse(&arguments(line), no_file),
                Ok(LedgerCommand::ArchiveFile {
                    name: "acme".into(),
                    archive: "OLD".into(),
                    clean,
                })
            );
        }
        assert_eq!(
            parse(&arguments("delete-archive acme OLD"), no_file),
            Ok(LedgerCommand::DeleteArchive {
                name: "acme".into(),
                archive: "OLD".into(),
                confirm: None,
            })
        );
        for refused in [
            "start-over acme",
            "start-over --keep clean-slate",
            "start-over acme --keep",
            "start-over acme --keep everything",
            "start-over acme --keep clean-slate --keep keep-accounts",
            "start-over acme --keep clean-slate --confirm",
            "start-over acme --keep clean-slate --confirm acme --confirm acme",
            "start-over acme --keep clean-slate --clean",
            "start-over acme --keep fetch-again --remove-banks",
            "archives",
            "archives acme --confirm acme",
            "restore acme",
            "restore acme OLD --remove-banks",
            "archive-file acme",
            "archive-file acme OLD --confirm acme",
            "delete-archive acme",
            "delete-archive acme OLD --keep clean-slate",
            "remove acme --confirm acme",
            "remove acme --remove-banks",
        ] {
            assert!(parse(&arguments(refused), no_file).is_err(), "{refused:?}");
        }
    }

    /// 015 unit 5: a start-over, a restore and a delete ask for the company's
    /// name on a terminal and send what was typed; with `--confirm` nothing is
    /// asked, and with neither nothing is sent. The question says when banks
    /// go for good.
    ///
    /// Bug-catch: SO-R47 (the name filled in without asking).
    #[test]
    fn the_companys_name_is_typed_again_before_anything_is_sent() {
        let parsed = |line: &str| parse(&arguments(line), no_file).expect("parses");
        let never = |question: &str| -> Result<String, String> { panic!("asked {question:?}") };
        for line in [
            "start-over acme --keep clean-slate",
            "restore acme OLD",
            "delete-archive acme OLD",
        ] {
            let refused = confirmed(parsed(line), false, never).expect_err("refused");
            assert!(refused.contains("--confirm NAME"), "{line}: {refused}");
            let typed = confirmed(parsed(line), true, |question| {
                assert!(
                    question.contains("acme") && question.ends_with("to go on: "),
                    "{question}"
                );
                Ok("amce".to_owned())
            });
            assert_eq!(
                typed,
                Ok(parsed(&format!("{line} --confirm amce"))),
                "what was typed, for the node to judge"
            );
            let given = parsed(&format!("{line} --confirm acme"));
            assert_eq!(confirmed(given.clone(), true, never), Ok(given));
        }
        let mut asked = Vec::new();
        for line in [
            "start-over acme --keep clean-slate",
            "start-over acme --keep clean-slate --remove-banks",
        ] {
            confirmed(parsed(line), true, |question| {
                asked.push(question.contains("removed at Plaid, for good"));
                Ok("acme".to_owned())
            })
            .expect("confirmed");
        }
        assert_eq!(asked, [false, true], "the banks, only when they go");
        assert_eq!(
            confirmed(parsed("remove acme"), false, never),
            Ok(parsed("remove acme")),
            "no other command asks"
        );
    }

    /// 015 unit 5: a company's books started over, its archives listed,
    /// downloaded, put back and deleted, all through the node endpoint: each
    /// `--keep` the node knows, the name compared by the node, and a file
    /// past what other answers may hold.
    ///
    /// Bug-catch: SO-R48 (an archive's file cut at the usual answer's size)
    /// and SO-R49 (`--clean` ignored: the stored records handed out as the
    /// clean file).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_cli_starts_a_company_over_and_handles_its_archives() {
        let node = crate::ledger_admin::test_node::node().await;
        let folder = node.ledgers_directory().join("acme");
        let port = serve(&node).await;
        let run = |line: String| run_line(port, line);
        run("add acme".into()).await.expect("added");
        assert_eq!(
            run("archives acme".into()).await.expect("listed"),
            "acme has no archives.\n"
        );
        let refused = run("start-over acme --keep clean-slate --confirm amce".into())
            .await
            .expect_err("refused");
        assert!(refused.contains("(NAME_MISMATCH)"), "{refused}");
        let mut archived = String::new();
        for keep in [
            "clean-slate",
            "keep-accounts",
            "fetch-again",
            "drop-bank-accounts",
        ] {
            let started = run(format!("start-over acme --keep {keep} --confirm acme"))
                .await
                .expect("started over");
            assert!(
                started.starts_with("Started acme over, served at /ledgers/acme/graphql."),
                "{started}"
            );
            archived = started
                .lines()
                .find_map(|line| line.strip_prefix("  old books: archived as "))
                .expect("the archive's name")
                .to_owned();
            assert!(archived.ends_with(keep), "{archived}");
            assert_eq!(
                started.contains("being fetched again"),
                keep == "fetch-again",
                "{started}"
            );
        }
        let listed = run("archives acme".into()).await.expect("listed");
        assert_eq!(listed.lines().count(), 5, "{listed}");
        let row = listed
            .lines()
            .find(|line| line.starts_with(&archived))
            .expect("its row");
        assert!(row.ends_with("  operator"), "{row}");

        // The books as stored, longer than any other answer may be; a clean
        // file of them leaves the comments out.
        let file = folder.join("archives").join(&archived).join("ledger.bean");
        let mut stored = std::fs::read_to_string(&file).expect("the archive's books");
        while stored.len() < 5 * 1024 * 1024 {
            stored.push_str("; a comment as long as it takes to pass four mebibytes\n");
        }
        std::fs::write(&file, &stored).expect("written");
        let given = run(format!("archive-file acme {archived}"))
            .await
            .expect("the file");
        assert!(given == stored, "{} bytes of {}", given.len(), stored.len());
        let clean = run(format!("archive-file acme {archived} --clean"))
            .await
            .expect("the clean file");
        assert!(
            !clean.contains("as long as it takes") && clean.contains("option \""),
            "{}",
            clean.chars().take(400).collect::<String>()
        );

        let restored = run(format!("restore acme {archived} --confirm acme"))
            .await
            .expect("restored");
        assert!(
            restored.starts_with(&format!("Put acme's books from {archived} back")),
            "{restored}"
        );
        let replaced = restored
            .lines()
            .find_map(|line| line.strip_prefix("  replaced:  archived as "))
            .expect("the archive made")
            .to_owned();
        let deleted = run(format!("delete-archive acme {replaced} --confirm acme"))
            .await
            .expect("deleted");
        assert_eq!(
            deleted,
            format!("Deleted acme's archive {replaced}, for good.\n")
        );
        let listed = run("archives acme".into()).await.expect("listed");
        assert!(
            listed.lines().count() == 4
                && !listed.contains(&archived)
                && !listed.contains(&replaced),
            "three left: {listed}"
        );
        node.admin.stop_all().await;
    }

    /// 015 unit 5: what a refusal means on this command line: the API's
    /// `removeBanks` is `--remove-banks`, its `restartLedger` a command, and a
    /// change the node is still doing isn't run again blind. 024: the
    /// `--remove-banks` hint comes from the refusal's extensions, never from
    /// its words: for banks named without `plaidOff`, not with it, and not to
    /// a start-over run with `--remove-banks` already.
    ///
    /// Bug-catch: SO-R54 (the node's message handed over as it is, so the
    /// operator is told to pass an argument the command doesn't have); SO-R62
    /// (the hint back on the words `removeBanks: true`, so a reworded message
    /// loses it and Plaid off gets it); SO-R63 (the hint to a start-over that
    /// passed `--remove-banks` already).
    #[test]
    fn a_refusal_says_what_to_do_on_the_command_line() {
        use serde_json::{json, Value};
        let explained = |line: &str, message: &str, extensions: Value| {
            let answer = json!({ "errors": [{ "message": message, "extensions": extensions }] });
            super::refusal_of(&parse(&arguments(line), no_file).expect("parses"), &answer)
                .expect("a refusal")
        };
        let start = "start-over acme --keep clean-slate";
        let named = json!({ "code": "BANKS_CONNECTED", "banks": ["First Bank"] });
        let banks = "Pass removeBanks: true to remove them";
        assert!(explained(start, banks, named.clone()).contains("--remove-banks"));
        let reworded = "Say so to remove First Bank";
        assert!(
            explained(start, reworded, named.clone()).contains("--remove-banks"),
            "from the extension, whatever the words"
        );
        let off = json!({ "code": "BANKS_CONNECTED", "plaidOff": true });
        assert_eq!(
            explained(start, banks, off),
            format!("{banks} (BANKS_CONNECTED)"),
            "the option would not help"
        );
        let meanwhile = "ledger \"acme\" has 1 bank connection(s) through Plaid";
        assert_eq!(
            explained(&format!("{start} --remove-banks"), meanwhile, named.clone()),
            format!("{meanwhile} (BANKS_CONNECTED)"),
            "already passed: a bank connected meanwhile gets no hint"
        );
        let bare = json!({ "code": "BANKS_CONNECTED" });
        assert_eq!(
            explained(start, banks, bare),
            format!("{banks} (BANKS_CONNECTED)"),
            "no extension, no hint"
        );
        assert_eq!(
            explained("remove acme", banks, named),
            format!("{banks} (BANKS_CONNECTED)")
        );
        let code = |code: &str| json!({ "code": code });
        let unfinished = "restartLedger finishes it";
        for line in [start, "restore acme OLD", "delete-archive acme OLD"] {
            assert!(explained(line, unfinished, code("START_OVER_UNDER_WAY"))
                .contains("company restart acme"));
        }
        let late = "the request ran past the limit";
        for line in [start, "restore acme OLD", "delete-archive acme OLD"] {
            assert!(
                explained(line, late, code("REQUEST_TIMEOUT")).contains("before running it again")
            );
        }
        assert!(
            explained("archives acme", late, code("REQUEST_TIMEOUT")).contains("again in a minute")
        );
        assert_eq!(
            explained("list", late, code("REQUEST_TIMEOUT")),
            format!("{late} (REQUEST_TIMEOUT)")
        );
    }

    /// 015 unit 5: the installed `openledger company` hands each of these
    /// commands to `gl-node ledger` whole, in the words it parses. The
    /// installer's command runs as it is, with `docker` standing in for the
    /// node's container and no terminal.
    ///
    /// Bug-catch: SO-R50 (`--remove-banks` and `--confirm` left behind by the
    /// installed command).
    #[test]
    fn the_installed_command_hands_its_company_commands_over_whole() {
        let installer = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../deploy/install/install.sh");
        let installer = std::fs::read_to_string(installer).expect("install.sh");
        let command: String = installer
            .lines()
            .skip_while(|line| *line != "put /usr/local/sbin/openledger 0755 <<'COMMAND'")
            .skip(1)
            .take_while(|line| *line != "COMMAND")
            .map(|line| format!("{line}\n"))
            .collect();
        let settings = tempfile::NamedTempFile::new().expect("settings");
        let named = "settings=/opt/openledger/settings\n";
        assert_eq!(command.matches(named).count(), 1, "where its settings are");
        let command = command.replace(named, "settings=$SETTINGS\n");
        for line in [
            "start-over acme --keep clean-slate --remove-banks --confirm acme",
            "archives acme",
            "restore acme OLD --confirm acme",
            "archive-file acme OLD --clean",
            "delete-archive acme OLD --confirm acme",
        ] {
            let output = std::process::Command::new("bash")
                .arg("-c")
                .arg(format!(
                    "id() {{ printf 0; }}\ndocker() {{ printf '%s\\n' \"$@\"; }}\n{command}"
                ))
                .args(["openledger", "company"])
                .args(line.split(' '))
                .env("SETTINGS", settings.path())
                .stdin(std::process::Stdio::null())
                .output()
                .expect("bash runs");
            let printed = String::from_utf8(output.stdout).expect("text");
            let handed = printed
                .strip_prefix("exec\nopenledger-node\ngl-node\nledger\n")
                .unwrap_or_else(|| {
                    panic!(
                        "{line}: {printed}{}",
                        String::from_utf8_lossy(&output.stderr)
                    )
                });
            assert_eq!(
                parse(&arguments(handed), no_file),
                Ok(parse(&arguments(line), no_file).expect("parses")),
                "{line}"
            );
        }
    }

    /// 015 unit 5: an archive's size, in the list.
    ///
    /// Bug-catch: SO-R55 (a unit skipped, so a 5 MiB archive reads as KiB).
    #[test]
    fn a_size_reads_as_a_person_says_it() {
        for (bytes, read) in [
            (0.0, "0 B"),
            (1023.0, "1023 B"),
            (1536.0, "1.5 KiB"),
            (5.0 * 1024.0 * 1024.0, "5.0 MiB"),
            (3.0 * 1024.0 * 1024.0 * 1024.0, "3.0 GiB"),
        ] {
            assert_eq!(super::readable_size(bytes), read);
        }
    }

    /// `node` served on loopback: its port.
    async fn serve(node: &crate::ledger_admin::test_node::Node) -> u16 {
        let application = node.application.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let port = listener.local_addr().expect("address").port();
        tokio::spawn(async move { axum::serve(listener, application).await });
        port
    }

    /// `gl-node ledger LINE` against the node on `port`.
    async fn run_line(port: u16, line: String) -> Result<String, String> {
        tokio::task::spawn_blocking(move || {
            let command = parse(&arguments(&line), no_file).expect("parses");
            super::execute(
                "127.0.0.1",
                port,
                Some(crate::ledger_admin::test_node::OPERATOR),
                &command,
            )
        })
        .await
        .expect("joined")
    }

    /// The CLI adds, lists, restarts and removes ledgers through the node
    /// endpoint, and a refusal comes back as the node's message and code.
    /// A label given to `add` is written and listed (011 unit 2).
    ///
    /// Bug-catch: send the CLI's requests to `/graphql` and every command is
    /// answered by the config file's ledger, which has no `addLedger`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_cli_adds_lists_and_removes_ledgers_through_the_node() {
        let node = crate::ledger_admin::test_node::node().await;
        let port = serve(&node).await;
        let run = |line: &str| run_line(port, line.to_owned());
        let added = run("add acme").await.expect("added");
        assert!(
            added.starts_with("Added ledger acme, served at /ledgers/acme/graphql."),
            "{added}"
        );
        let listed = run("list").await.expect("listed");
        assert!(
            listed
                .lines()
                .any(|line| line.starts_with("acme ") && line.contains("served")),
            "{listed}"
        );
        let restarted = run("restart acme").await.expect("restarted");
        assert!(
            restarted.starts_with("Restarted ledger acme"),
            "{restarted}"
        );
        let removed = run("remove acme").await.expect("removed");
        assert!(
            removed.starts_with("Removed ledger acme") && removed.contains(".removed"),
            "{removed}"
        );
        let refused = run("remove acme").await.expect_err("refused");
        assert!(refused.contains("NO_SUCH_LEDGER"), "{refused}");
        // 011 unit 2: a label given at creation is written, and listed.
        let labelled = run("add beta --label Beta").await.expect("added");
        assert!(labelled.contains("  label:    Beta\n"), "{labelled}");
        let listed = run("list").await.expect("listed");
        assert!(listed.contains("    label: Beta\n"), "{listed}");
        node.admin.stop_all().await;
    }
}
