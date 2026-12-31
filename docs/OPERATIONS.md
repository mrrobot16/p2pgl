# Operating a gl-node

How to set up, back up, upgrade, roll back and watch a node. The README is the
reference for every config option; this page is the procedure.

## Installing on a server

`deploy/install/install.sh` sets up a production node on a fresh Ubuntu
(22.04 or later) or Debian (12 or later) server, amd64 or arm64 (README,
*Installing on a server*):

1. **Before:** a server you can reach over SSH, and a domain name whose A (or
   AAAA) record points at it. Ports 80 and 443 must reach the server from the
   internet: the certificate authority checks the domain through them.
2. **Run** `sudo bash install.sh --domain ledger.example.com --email
   you@example.com`. It says what it does, step by step, and stops at the
   first problem with the reason.
3. **Keep the operator key** it prints, somewhere safe. It is the node's own
   key, admin of every company: use it to add companies and people, and give
   each person a key of their own.
4. **Add a company and its people** with the `openledger` command, below.

A UI that adds companies itself (`addLedger`) needs the node endpoint, which
the installer leaves off: `--node-endpoint` turns it on at the end of the
run, or `openledger node-endpoint on` any time (*The node endpoint in a
browser*).

**Day to day**, as root on the server (`sudo openledger help`):

| Task | Command |
|---|---|
| Add a company | `openledger company add acme [--label "Acme Plumbing LLC"]` — a mesh of its own, signing and P2P on, the next free UDP port of the firewall's range; it prints the node id and port. The label is the name a UI shows; an admin can change it later (`setLabel`, README *Who am I, and the company's label*) |
| See the companies | `openledger company list` — served or not and why, port, node id, label |
| Pick up an edited `ledger.json` | `openledger company restart acme` |
| A company leaves | `openledger company remove acme` — its folder moves to `ledgers/.removed/`, nothing deleted |
| Start a company's books over | `openledger company start-over acme --keep keep-accounts` — its books go into an archive and it starts again on empty ones, with the same people. Read *Starting a company over* first |
| Its archived books | `openledger company archives acme` lists them; `… restore acme ARCHIVE` puts one back, `… archive-file acme ARCHIVE --clean > old.bean` writes one to a file, `… delete-archive acme ARCHIVE` deletes one for good |
| Give someone access | `openledger person add acme --name "Ana Ruiz" --role write [--expires 2026-12-31]` — prints their key once |
| See, rename, revoke | `openledger person list acme`, `… rename acme USER_ID --name …`, `… revoke acme USER_ID` |
| Another server for a company | `openledger invite acme`, then `openledger join` there and `openledger accept` on every server already serving it — below |
| Back up now | `openledger backup` — the node stops for seconds; one runs every night anyway; `openledger backups` lists them — below |
| Put back a backup | `openledger restore FILE` — the current data moved aside, nothing deleted |
| Upgrade, roll back | `openledger upgrade --version X.Y.Z` (a backup first), `openledger rollback` — below |
| The operator key | `openledger key` |
| Is it all right? | `openledger status` — the services, the node's version, `https://DOMAIN/health` through Caddy, whether the node endpoint is on, the last backup, the companies; exits non-zero if HTTPS fails or the last backup is two days old |
| What is it doing? | `openledger logs` — the node's last 200 lines, then exit; `--tail` keeps streaming; `openledger logs acme` keeps acme's lines among them (not `acme-eu`'s), `--http` the request lines (one per request: company, user id, operation, status, time, caller), `--no-strangers` without the ones no key let through; `-n 5000` looks further back, `--since 1h` starts an hour ago; *What to watch*, *Requests* |
| Which requests are logged | `openledger request-log` says which (and whether the running node was started with it); `openledger request-log key-holders` logs only requests a key let through, `off` none, `on` every one (the default). It restarts the node, and the node's earlier lines go with the old container (`openledger logs` then starts from the restart) |
| A UI that adds companies | `openledger node-endpoint on` serves the node endpoint, `https://DOMAIN/node/graphql`, to the operator key (off by default); `--from 203.0.113.7` (as many as you like, addresses or ranges) only from those; `off` stops it; alone it says which. It restarts Caddy, not the node. Read *The node endpoint in a browser* first |

Each runs the node's own command (`gl-node ledger`, `gl-node user`) in its
container, with its key; the node judges every change, as *Adding a company*
and *People and keys* describe. A company's clients use
`https://DOMAIN/ledgers/acme/graphql` with their own keys.

What it leaves on the server:

| Path | What it is |
|---|---|
| `/opt/openledger/env` | The operator key (`GL_NODE_API_KEY`), root only |
| `/opt/openledger/secrets.env` | The key the companies' bank tokens are encrypted under (`GL_NODE_SECRETS_KEY`) and the Plaid credentials you add, root only. **Not in any backup** — keep a copy off the server: *Bank connections (Plaid)* |
| `/opt/openledger/settings` | The domain and the installer's options, for the `openledger` command and for running the installer again on an upgrade |
| `/opt/openledger/install.sh` | The installer that last ran to the end, root only (an upgrade keeps it for a rollback) |
| `/opt/openledger/previous/` | After an upgrade: the backup, binary, image name and installer a rollback goes back to |
| `/etc/systemd/system/openledger-backup.{service,timer}`, `openledger-resume.service` | The nightly backup; at boot, the node a backup or restore had stopped |
| `/var/lib/openledger/backups` | The backups, root only: the 14 newest |
| `/opt/openledger/compose.yml` | The two services, `openledger-node` and `openledger-caddy` |
| `/opt/openledger/caddy/Caddyfile` | HTTPS for the domain, forwarding `/graphql`, `/ledgers/*` and `/health` only; Caddy's admin API off; it imports the file below, which adds `/node/graphql` when the node endpoint is on |
| `/opt/openledger/caddy/node-endpoint.caddy` | Whether `/node/graphql` is forwarded too: `openledger node-endpoint`'s, which the installer writes only when it is missing (off), so upgrades keep it; one edited by hand is kept as `.edited` when the command writes it |
| `/opt/openledger/.installed/` | Hashes of the files the installer wrote, so a later run can tell its own from your edits |
| `/opt/openledger/image/` | The node's image: the verified binary on the project's pinned Debian base |
| `/var/lib/openledger/data` | The node's config, books, keys and companies, owned by the `openledger` system user (no login): **what you back up** |
| `/var/lib/openledger/caddy` | Caddy's certificates |

Both containers use the host's network: the node listens on `127.0.0.1:4000`
only, and Caddy on 80 and 443; nothing is published through Docker (whose
port rules would bypass the firewall). The firewall (`ufw`) admits the SSH
ports SSH listens on (from `sshd -T`, its sockets and `ssh.socket`; it
refuses to go on when it cannot tell, and `--ssh-port` names one), 80/tcp,
443/tcp and udp (HTTP/3), and 4433–4532/udp, and refuses everything else it
did not already admit; with `--no-firewall` it is left to you (a cloud
provider's firewall, say), with the same ports. The operator key is readable
by root alone — and by anyone in the `docker` group, which is root in all but
name: add no one to it.

Running the installer again is safe: it reports each part as unchanged, and
"Nothing to change" when all are. With another `--binary`, `--version` or
`--email` it updates the files it wrote and restarts what uses them. A file
it wrote and you edited is kept, with its version beside it as `FILE.new` for
you to compare. The operator key is printed once, on a terminal; into a log
(cloud-init, a pipe) it says where the key is instead. To see the
operator key again: `sudo sed -n 's/^GL_NODE_API_KEY=//p' /opt/openledger/env`.

The installer runs from a file — download it, check it against `SHA256SUMS`,
run it — not from a pipe (`curl … | bash`), which it refuses before changing
anything: it keeps a copy of itself for upgrades and rollbacks.

## Joining a second server

A company served by two servers or more keeps working while one is down: each
holds its books, takes writes and replicates them to the others. With every
server set up by the installer, each with its own domain:

1. **On a server already serving acme**, `sudo openledger invite acme` prints
   one line, `openledger-invite-v1.…`: acme's mesh, this server's node id and
   address (its domain and acme's UDP port), every other server already in the
   mesh, and the mesh's relay, admin nodes and format.
2. **On the new server**, `sudo openledger join` and paste the line (it is read
   from the terminal, so it is in no shell history or process list). acme is
   added there in the same mesh, on a free port of its own, with every server
   of the invitation as its peers, and takes acme's history from the inviter.
   It prints the node ids it now trusts and a reply, `openledger-reply-v1.…`.
3. **On every server already serving acme** — not only the inviter —
   `sudo openledger accept` and paste the reply: the new server joins acme's
   peers there, and acme restarts with it. Each prints the node id it admitted;
   compare it with the one the new server printed.

A server that has not accepted the new one's reply takes no records from it —
a node takes records only from the peers it lists — so with three servers or
more, accept on each, or their books drift apart. From then on an entry
written on any reaches the others in seconds, and the company's people —
their keys are in its books — use any of them
(`https://<any domain>/ledgers/acme/graphql`).

**Keep the invitation like a password** until it has been used: it carries the
mesh's join credential (its gossip topic, with a member's id and address).
Neither line grants anything alone — a server joins only when the others'
operators accept its reply — but a reply decides whom a server trusts: take
it only from the server you invited, over a channel you trust, and compare
the node ids.

What it needs: each server reaches the others at their domains on the
companies' UDP ports (4433–4532), which the installer's firewall admits; a
mesh with its own relay passes the relay on in the invitation. Servers behind a
home or office router without a public address need that relay (*Running a
relay*).

Without the installer: `gl-node ledger invite NAME --address HOST`, `gl-node
ledger join - --address HOST --new-mesh FROM-TO` and `gl-node ledger accept
-` do the same, the line on stdin (or as the argument), `HOST` being how the
other servers reach this one.

## Backups, restore, upgrade and rollback on an installed server

What *Backups*, *Restoring a backup*, *Upgrading* and *Rolling back* below
describe by hand, the `openledger` command does on a server the installer set
up, as root:

- **Backups.** Every night (`openledger-backup.timer`, between 03:00 and
  03:30 the server's time, or at the next boot after a missed night), and
  whenever you run `openledger backup`: the node stops — every company folds
  its journal in, and the other servers of each mesh keep serving — its data
  is archived with the server's settings and operator key, and it starts
  again, usually within seconds. A node that was already stopped is archived
  as it is and left stopped. The archive is
  `/var/lib/openledger/backups/openledger-<UTC time>.tar.gz`, readable by
  root alone; the 14 newest are kept, and the one a rollback needs besides.
  `openledger backups` lists them, and `openledger status` names the newest
  and fails once it is two days old: a nightly backup that fails says so
  nowhere else (`journalctl -u openledger-backup` says why). **Copy them off
  the server, encrypted:** they hold the node's keys (*What a node keeps*),
  and a backup on the server it backs up is lost with it. If the server goes
  down while a backup has the node stopped, `openledger-resume.service`
  starts it at the next boot.
- **Restore.** `openledger restore FILE` stops the node, moves its data aside
  to `/var/lib/openledger/data.before-restore-<time>` — never deleted: remove
  it yourself once you are sure — puts the backup's data in its place and
  starts the node. A company added since the backup is in the moved-aside
  data, not in the restored books. So is a bank connected since the backup
  (its token, in the moved-aside `ledgers/<name>/secrets.json`): disconnect
  such banks before restoring, or remove them in the Plaid Dashboard, before
  you delete the moved-aside folder — *Bank connections (Plaid)*. A restore cut short (the server went
  down halfway) leaves the node stopped at the next boot, and `openledger
  status` says *RESTORE NOT FINISHED*, naming the backup it was restoring:
  run the restore again. Until then backups are refused, so the half-restored
  data never becomes the newest backup. Then check as
  *Restoring a backup* says, step 3, and **on a mesh make no write until this server has caught
  up**, step 4: the command prints both. The settings and operator key in the
  archive are not put back: on a new server, copy the archive's `env` (if the
  old operator key is to keep working) and your saved `secrets.env` (if a
  company has banks connected) into `/opt/openledger/` (`sudo mkdir -p
  /opt/openledger` first) **before** installing,
  install with the same domain — it keeps both — and restore. Copied in after
  installing, they take
  `docker compose -f /opt/openledger/compose.yml up -d --force-recreate node`:
  a restart alone keeps the old keys.
- **Upgrade.** `openledger upgrade --version X.Y.Z` fetches the release's
  installer, checks it against the release's `SHA256SUMS`, takes a backup,
  keeps what a rollback needs in `/opt/openledger/previous/` — that backup,
  the binary the node runs (copied out of its container), its image's name
  and the installer that set it up — and runs the new installer with this
  server's settings: it fetches and checks the new binary and restarts the
  node on it. `--binary FILE` installs a binary you have instead, with the
  installer already on the server (or `--installer FILE`). Read the CHANGELOG
  first, and upgrade every server of a mesh, one at a time, as *Upgrading*
  says; then run its checks. An upgrade that fails says where the node is
  — on the release it ran, or on the new one when the installer failed after
  starting it (at its HTTPS check, say) — and `openledger status` says
  *UPGRADE NOT FINISHED*: fix the cause and run the upgrade again, or the
  installer by hand (either finishes it; a rollback then still goes back to
  the release and the backup from before the first attempt), or roll back.
  The node need not be running to be upgraded.
- **Rollback.** `openledger rollback` goes back to before the last upgrade:
  it restores the backup the upgrade took — **writes made since the upgrade
  are lost**, so list them first (banks connected since the upgrade too:
  disconnect them first, or their tokens stay only in the moved-aside data);
  on a terminal it asks you to type `rollback` — and reinstalls the previous binary with the previous
  installer, which starts the node on the restored books: the newer release
  never boots on them. The previous image is used again, not rebuilt. It goes
  back one upgrade, once. Roll back every server of the mesh, as you
  upgraded them. If the previous installer fails (`openledger status` says
  *ROLLBACK NOT FINISHED*), the books stay restored, and the command says
  where the node is: stopped, unless the installer failed after starting the
  previous release. No backup, boot or restore starts it, and an upgrade is
  refused, until `openledger rollback`, run again once the cause is fixed,
  goes on from there. A crash during a rollback's own restore is the same:
  run the rollback again, and it does the restore again. Meanwhile the
  installer, run by hand, refuses to start the node, as it does after a
  restore cut short.

An upgrade and a rollback are refused while `/opt/openledger/compose.yml`
differs from what the installer wrote: they change the node's image there,
and an edited file is kept (*Installing on a server*). Undo the edit first.

Two of these never run at once, nor the installer beside them: a nightly
backup that starts during a restore or an upgrade is refused, and runs the
next night. Rehearsed on a fresh VM by `scripts/rehearse_backup.sh`, all but
`--version`'s download, which needs a published release after 0.3.0.

## The production template

[`deploy/gl-node.production.json`](../deploy/gl-node.production.json) is a
config for the **Docker image**: its paths are under `/data` (the image's
working directory — a node refuses a `ledgerPath` outside its working
directory), and it binds `0.0.0.0` inside the container, which is safe only
because the container's port is published on the host's loopback interface
(`-p 127.0.0.1:4000:4000`, README *Docker*). The node's other companies'
ledgers go in `/data/ledgers` (`ledgersDir`), in the same volume
(*Adding a company*). For a node run directly on a host,
change `bindAddress` to `127.0.0.1`, put the HTTPS terminator on the same host,
and make the paths relative to the directory the node runs in.

On any bind other than loopback the node must sit behind an HTTPS terminator (a
reverse proxy); it does not serve TLS itself (`tls.mode: "terminated"`). Only the
terminator listens publicly.

### Before the first boot

As shipped, the template **refuses to boot** until these are set — the refusal
names what is missing:

| Setting | What to put there |
|---|---|
| `p2p.swarmTopic` | A topic of your own for this mesh, e.g. `openledger/<uuid>`; the public default is refused. The same value on every node of the mesh. |
| `p2p.meshId` | **New mesh:** a fresh random UUID (`uuidgen`), the same on every node. **Existing mesh:** its current `swarmTopic`, copied byte for byte (README, *Mesh identity*). Never reuse a value from this repository or another mesh. |
| `GL_NODE_API_KEY` (environment) | `openssl rand -hex 32`, a different key per node. Keep it out of the config file and out of shell history (a `.env` file only the node's user can read). |
| `p2p.relayUrl` **or** `p2p.peerAddresses` | How the nodes find each other — the template runs `relayMode: "custom"`, which never uses n0 and refuses to boot with neither. **`relayUrl`**: `https://<your relay>` (see *Running a relay*), the same on every node; nodes behind routers reach each other through it. **`peerAddresses`**: each peer's `host:port`, for nodes with reachable addresses — and then a fixed `p2p.listenPort` (UDP) on every node, open in its firewall. Both together is fine. |

These **boot without being set, but the node is not ready** until they are:

| Setting | If left as shipped |
|---|---|
| `allowedHosts` | `ledger.example.com` matches no real request: every API call gets `403`. Set the host name clients use through the terminator. |
| `trustedProxies` | Every client behind the terminator shares one rate-limit bucket (boot warns). Set the exact IP address the terminator connects from. |
| `p2p.bootstrapEndpointIds` | Empty: the node accepts writes but **takes no records from any peer** — it is a mesh of one, and boot only says so at INFO. List the EndpointIds of the other nodes: run `gl-node --node-id` on each (same config and key path as the node; it creates the key on first use and starts nothing). |

## Running a relay

A mesh whose nodes sit behind routers (offices, laptops) needs a relay: a
small server with a public address that every node connects out to, and that
passes their traffic when they cannot reach each other directly. It is the
official `iroh-relay` server; `deploy/iroh-relay/` builds it at the version the
nodes use. Traffic through it stays end-to-end encrypted — the relay sees which
nodes talk to each other and when, never ledger data — and it is yours, so n0
sees nothing.

1. **A server and a name.** Any small Linux server with a public IP. Point a
   DNS name at it (`relay.example.com`), and open TCP 443 and 80 and UDP 7842.
   Port 443 must reach the relay directly — no proxy that terminates TLS in
   front of it: the relay serves its own HTTPS, and Let's Encrypt validates it
   on that port.
2. **The config.** Copy `deploy/iroh-relay/relay.toml.example` to `relay.toml`
   and fill in the hostname, a contact address for Let's Encrypt, and the
   allowlist: the EndpointId of **every node of the mesh** (`gl-node --node-id`
   on each). The relay obtains and renews its certificate from Let's Encrypt
   by itself. Nodes accept only a certificate from a public authority; a relay
   with a company's own certificates is planned (`relayCaCert`), not supported
   yet.
3. **Run it.**
   ```bash
   docker build -t openledger/iroh-relay:1.0.3 deploy/iroh-relay
   docker run -d --restart unless-stopped --name iroh-relay \
     -p 80:80 -p 443:443 -p 7842:7842/udp \
     -v "$(pwd)/relay.toml:/etc/iroh-relay/relay.toml:ro" \
     -v iroh-relay-certs:/var/lib/iroh-relay \
     openledger/iroh-relay:1.0.3
   ```
4. **The nodes.** Each sets `"relayMode": "custom"` and
   `"relayUrl": "https://relay.example.com"` — one relay per mesh, the same URL
   on every node. A node's boot log then says `p2p.relayMode is custom — the
   mesh's own relay and direct addresses only; nothing goes to n0`.
5. **Adding or removing a node:** edit the allowlist and restart the relay
   (`docker restart iroh-relay`); nodes reconnect on their own. The image
   refuses to start without `relay.toml` mounted, rather than run open. A node not on
   the allowlist is refused outright — it never comes online at the relay.

**One relay per mesh.** A node registers at exactly one relay, and that is
where its peers look for it. If the relay is down, nodes that can reach each
other directly (same network, or `peerAddresses`) keep syncing; the rest wait
until it is back. Watch it like any service: that the container is running
and `https://relay.example.com/` answers, and its log (`docker logs
iroh-relay`) — a node it refuses shows as a `not authorized` warning, which
does not name the node, so compare the allowlist with the nodes' ids when one
cannot connect.

For a **hosted relay serving many customers**, the example config shows an HTTP
check instead of the allowlist: the relay asks your service about each
connecting node, so admitting or removing one needs no restart.

## What a node keeps

| File | What it is | Back it up? |
|---|---|---|
| `ledger.bean` | The ledger, in Beancount format | **Yes** |
| `ledger.bean.journal` | Writes not yet folded into the `.bean` (the commit journal); a clean stop folds it in | **Yes**, together with the `.bean`, when present |
| `ledger.bean.journal.torn-*` | A journal set aside after a crash cut a record short; no boot reads it | Keep it with the backup for diagnosis |
| `iroh.secret` (`p2p.secretKeyPath`) | The node's key: its network identity **and** its signing key | **Yes**, separately and offline — see below |
| the config file | The node's settings | Yes |
| the API key | Wherever `GL_NODE_API_KEY` comes from (or `data/api.key` on a loopback node with no proxy in front) | Yes, as a secret |
| `ledger.bean.lock` | A lock held while the node runs | No |
| `ledgersDir/<name>/` (`data/ledgers/…`) | Each other ledger's folder: its `ledger.json`, `.bean`, journal and `iroh.secret`, the same files as above | **Yes**, every folder, its key apart like the node's |
| `ledgersDir/.removed/` | Removed ledgers' folders, whole (*Adding a company*) | Yes, for as long as you must keep a former client's books |
| `ledgersDir/<name>/archives/<UTC time>-<kind>/` | A company's books from before a start-over or a restore: its `.bean`, bank inbox, `iroh.secret` and `ledger.json` then, and `banks.json`, what its bank accounts were mapped to (no token) (*Starting a company over*) | **Yes** (it is in `data/`), for as long as you may need those books |
| `ledgersDir/<name>/start-over.json` | There only while a start-over or a restore is under way; the next start of the node finishes it | With the folder; never delete it by hand |
| `ledgersDir/<name>/secrets.json` | A company's bank tokens (Plaid), encrypted under `GL_NODE_SECRETS_KEY` | **Yes** (it is in `data/`); the key apart, in `/opt/openledger/secrets.env` — *Bank connections (Plaid)* |
| `ledgersDir/<name>/bank-inbox.json` | A company's bank-feed inbox (008): bank transactions fetched and not yet booked, and the ignored ones; plain, owner-only, on the bank node only | **Yes** (it is in `data/`): Plaid does not send a transaction again once fetched, so one lost with the inbox before it was booked must be entered by hand from the bank statement. If the file cannot be read the company is not served (`docker logs openledger-node` names it): restore it from the last backup, or move it aside — the company is served again, and what it held must be entered by hand |
| `ledgersDir/<name>/statement-inbox.json` | The rows of the bank statements uploaded for a company (017), waiting or ignored, and what each upload held; plain, owner-only, on the server each statement was sent to | **Yes** (it is in `data/`). Lost, upload the statements again: a row booked before is offered again. If the file cannot be read the bank inbox answers an error (the log names the file): restore it from the last backup, or move it aside |

**The node key** is the node's identity on the mesh and the key its records are
signed with. Lose it and the node must rejoin under a new identity (every peer's
`bootstrapEndpointIds` changes). Leak it and anyone can write as that node: it
is a private key. Keep its backup encrypted and apart from the ledger backups.

## Backups

On a server the installer set up, `openledger backup` does what follows, and
runs every night (*Backups, restore, upgrade and rollback on an installed
server*, above).

1. Stop the node (`SIGTERM`, and wait for the process to exit; it exits 0).
2. Copy `ledger.bean` and, if present, `ledger.bean.journal` together, plus the
   config. On a node with several ledgers, copy every folder in `ledgersDir`
   too, `.removed/` included; each restores on its own, like a node of one.
3. Start the node again.

Back up while the node is stopped: a copy taken while it runs can pair a `.bean`
with a journal from a different moment, and that has not been tested. On a mesh
the other nodes keep serving meanwhile, and this one catches up on restart.

Keep backups off the machine and encrypted, and **test a restore** — a backup
nobody has restored is not yet a backup.

## Restoring a backup

1. Stop the node.
2. **Delete `ledger.bean` and `ledger.bean.journal`**, then copy the backup's
   files in. Boot reads the `.bean` and the journal together, so a journal left
   behind from after the backup would be merged into the "restored" ledger.
3. Start the node and check `{ verify { ok quarantined } }` — `ok` is `true` **and** `quarantined` is empty — and a balance you know.
4. **On a mesh, make no write on this node until it has caught up.** Its own
   records written after the backup now exist only on its peers; a write made
   before they come back can re-issue sequence numbers (lamport) this node has
   already signed — the duplicate the audits' M-18 fix exists to prevent. An
   entry entered again before its first copy comes back is in the books twice
   (since 0.11.0 each carries its own time), and is deleted like any other. Wait
   until `{ verify { nodesChecked } }` on this node equals a
   peer's, then resume writes.

## Upgrading

Upgrade **every node of a mesh**, one at a time, to the same release. A node
left on an older release may refuse records a newer one writes.

1. Read the CHANGELOG from your version up, *Breaking* first.
2. Stop the node and take a backup (above).
3. Replace the binary or image. Config keys added by the new release can be set
   now — an older binary refuses a config with keys it does not know.
4. Start it and check:
   - `GET /health` reports the new `version`;
   - `{ verify { ok quarantined } }`: `ok` is `true` and `quarantined` is empty
     (`ok` judges only the records the node serves, so it stays `true` while
     records are held back);
   - a balance you know is unchanged;
   - a record written on another node after this one restarted arrives here,
     and one written here arrives there;
   - the boot log has no line listed under *What to watch*.
5. Move to the next node.

## Rolling back

1. Before anything else, **list the writes made since the upgrade** (on every
   node): a rollback restores backups, and they will need entering again.
2. Stop the node.
3. Put back the previous binary or image, **and restore the backup taken before
   the upgrade** (*Restoring a backup*, above, including step 4). The previous
   release may not read what the new one wrote.
4. Remove config keys the previous release does not know.
5. Start it and run the same checks as after an upgrade.

Roll back every node of the mesh, as you upgraded every node.
Every release rehearses this upgrade and rollback from the previous release's
binary, on one machine (`docs/RELEASE.md`).

### To 0.12.0, the release with matching (from 0.11.0)

- **An installed server:** `openledger upgrade --version 0.12.0`. The
  installer is 0.11.0's but for its version, so `--binary` with this
  release's binary does as well.
- **No config key** is added or changed.
- **Upgrade every server of a company before anyone matches a bank row**
  (`matchBankTransactions`). The books agree on 0.11.0 too, but it takes a
  matched entry for one booked from the bank: it marks and locks the
  entry's first line and its date, not the matched line; and a bank
  server on 0.11.0 puts a deleted one's row back from the first line, with
  the entry's date and words, not as the bank sent it.
- **No file is added.** What a match says is in the books: the row's link
  on the entry, and the bank's date and words on the matched line. The
  bank inbox's file notes, beside the deletes it has handled, the matches
  whose rows it has put back (`returned`); 0.11.0 reads the file as it is.
- **A bank server still on 0.11.0 doesn't put back a row whose match was
  taken off** on another server, or lost to another server's edit: it
  knows only deletes. The row is back once that server is upgraded.
- **Going back to 0.11.0 without the backup, the books are read as they
  are:** the balances the same, the bank account's too, and a matched
  entry among those from the bank.
  Rehearsed for this release from 0.11.0's binary, with a match in the
  books, as the upgrade and the rollback to the backup are.
- **`tags` and `links` are answered sorted from the moment an entry is
  written through the API,** where the server that wrote it answered them
  as sent until its next restart. Nothing in the files changes. A line
  typed into the `.bean` with them out of order is answered as typed
  until the node next starts.
- **Cleared marks are records of their own** in the `.bean`
  (`event "openledger-cleared"`), written by `setCleared`. A server still
  on 0.11.0 keeps them in its file, passes them on to the company's
  other servers, and shows no marks itself: upgrade every server before
  people tick lines, or the ticks show on the upgraded servers only. No
  entry and no balance differs. Shown for this release with 0.11.0's
  binary between two servers on this one.
- **Going back to 0.11.0 without the backup, the marks stay in the file**
  unread, and are there again once the server is upgraded. Rehearsed from
  0.11.0's binary with a mark in the books.
- **Statement uploads know a row by more** (021). The statements' file
  beside the books (`statement-inbox.json`) keeps each new row's date,
  amount and currency, and for a row whose `bankId` met another row, that
  row. A server on 0.11.0 reads the file and drops those keys when it
  next writes it; nothing else of the file changes. Rows uploaded before
  the upgrade are read as they are: the account's first upload after it
  keeps what each said, where the row still waits or is ignored; one
  booked before that upload is known by its `bankId` alone, as on
  0.11.0. Going back to 0.11.0 without the backup drops what the rows
  said; after the next upgrade the rows that still wait are asked again,
  and those booked meanwhile are known by their `bankId` alone. Expect more rows
  marked as possible duplicates in Pending where statements of two kinds
  overlap: that is the same payment sent twice, for a person to ignore.
  The file grows by about 60 bytes more a row (*Sizing*).
  Rehearsed from 0.11.0's binary: it reads the file this release wrote,
  and the same statement sent again afterwards adds nothing.
- **Reconciliations are records of their own** in the `.bean` too
  (`event "openledger-reconciled"`, dated the statement's date), written
  by `reconcileAccount`: one record for each 1,000 lines of a statement.
  A server still on 0.11.0 keeps them in its file, passes them on to the
  company's other servers, and shows no line as reconciled; going back to
  0.11.0 without the backup they stay in the file unread, and are there
  again once the server is upgraded. Rehearsed from 0.11.0's binary with
  a reconciliation in the books, and shown with 0.11.0's binary between
  two servers on this release. No entry and
  no balance differs, and no `balance` line is written. Upgrade every
  server before people reconcile: on a server still on 0.11.0 the lines
  read as before and nothing says the account was reconciled. An undo
  (`event "openledger-reconciliation-undone"`) and a line set back (a
  record of marks with an `unreconciled` key) are kept and passed on the
  same way (022): rehearsed from 0.11.0's binary with a reconciliation
  undone, finished again and one of its lines set back, and shown with
  0.11.0's binary between two servers on this release.
- **Upgrade every server of a company before an admin closes the books**
  (`setClosingDate`, 023). A move of the closing date is a record of its
  own in the `.bean` (`event "openledger-books-closed"`). A server still
  on 0.11.0 keeps it in its file and passes it on, as it does every
  record it doesn't know, but refuses nothing: on it people can still
  change what the other servers hold closed, and every server then takes
  that change, as each takes what a peer sends. Going back to 0.11.0
  without the backup, the moves stay in the file unread and are in force
  again once the server is upgraded. Rehearsed from 0.11.0's binary with
  the books closed, and shown with 0.11.0's binary between two servers
  on this release: it keeps the move and passes it on, and an entry it
  writes in the closed period is listed by the others.
- **An `open` and a `close` say when they were written** (`entered-at`,
  023), as entries have since 0.11.0. A server still on 0.11.0 takes them
  from a peer as it takes an entry with it. What a server on 0.11.0 adds,
  changes or takes away in a period the others hold closed is listed by
  every upgraded server as a change made in a closed period
  (`closedPeriodExceptions`); its opens and closes, written without a
  time, never are.
- **An import never writes back what a person deleted** (025). The
  imports waiting on a server are read as they are; after the upgrade an
  entry of one that the books have deleted, by a person, shows `SKIPPED`
  where 0.11.0 had it waiting, and one deleted by an undo of its own
  approval still waits, approved again by restoring it. No file changes.
  Imports are the server's own: one approved on a server still on 0.11.0
  writes such entries back, as before.

### To 0.11.0, the release with starting over (from 0.10.0)

- **An installed server:** `openledger upgrade --version 0.11.0`. The
  `openledger` command has new `company` commands, so use the release's
  installer: with `--binary` alone the node is upgraded but the command stays
  0.10.0's (add `--installer` with 0.11.0's `install.sh`).
- **No config key** is added or changed.
- **Entries get a new key,** `entered-at`, when they were entered. 0.10.0 takes
  such an entry from a peer and keeps it, so a mesh can be upgraded one server
  at a time. But an edit made on 0.10.0 copies the old version's time to the
  new one, and what 0.10.0 enters has none: upgrade every server before
  relying on the times.
- **Upgrade every server of a company before anyone restores a deleted
  entry, voids one, changes several as a batch or undoes a batch**
  (`restoreTransactions`, `voidTransactions`, `changeTransactions`,
  `undoBatch`). The balances agree on 0.10.0 too, and going back to 0.10.0
  without the backup keeps them (a voided entry is in its journal at zero),
  but:
  - it lists no batch, and its edits copy the new `batch` key to the next
    version. No server lists that edit as the batch's, but it can change
    the time and the person a server on 0.11.0 shows for the batch;
  - it shows a restore as `POSTED_AGAIN` and a void as an edit;
  - its reports list a voided entry's accounts, at zero;
  - it lets a voided entry be edited, and its edits copy the new keys
    (`restores-txid`, `voided`) to the next version. With an amount, such a
    version isn't voided on 0.11.0;
  - a bank server on 0.10.0 leaves a restored transaction in its bank inbox
    (booking it there answers `ALREADY_BOOKED`).
- **The bank server's `bank-inbox.json`** keeps what the bank withdrew after
  the entry is deleted (`bankChanges`), and notes the restores it has handled
  beside the deletes (`returned`). Nothing to do. 0.10.0 reads the file as
  it is.
- **Upgrade every server of a company before booking from a statement.**
  An entry booked from one carries a `bankfile-` link, which 0.11.0 holds
  to a bank entry's rules. A server still on 0.10.0 takes it for a plain
  entry: it can void it there, or edit its date or bank line, and its
  delete with `excludeFromInbox` isn't marked, so the row comes back to
  wait. The books stay in step either way; what differs is what each
  server lets a person do.
- **A company's folder gains `statement-inbox.json`** once someone uploads
  a bank statement: the statements' rows waiting to be booked, the ignored
  ones, and what each upload held. It is that server's alone, readable by
  the node's user only, and is in every backup of the data folder. Lost,
  the statements are uploaded again; a row booked before is then offered
  again, marked as looking like its entry (`possibleDuplicate`): ignore
  it. Restore it with the books, from the same backup: put beside older
  books, a row booked since is neither in them nor waiting. 0.10.0 leaves
  the file alone, and
  the rows are there again after the next upgrade. Starting a company over
  moves it into the archive with the books, as `bank-inbox.json`.
- **A company's folder gains `imports/`** once someone sends a file to
  import: the files waiting to be approved, and each one's entries, readable
  by the node's user only (folder `0700`, files `0600`; one that others
  could write is not read, and the log says so). It is that server's alone,
  is not in the books, and is in every backup of the data folder: restore
  it with the folder's owner and modes kept (`cp -p`, `rsync -a`). Deleting
  it loses only what still waits. 0.10.0 leaves it alone. Starting a
  company over leaves it too: every entry of its imports then waits again,
  those approved before as well, to be approved into the new books or
  dropped.
- **Only the server that starts a company over needs 0.11.0** for that: its
  other servers see nothing of it.
- **Rolling back to 0.10.0:** follow *Rolling back* above. The backup taken
  before the upgrade has each company on the books it had then; with
  `openledger rollback`, a start-over made since is in the data moved aside.
  By hand, put back each company's whole folder. Banks removed since stay
  removed at Plaid (*Starting a company over*, the last part).
  - Without the backup, 0.10.0 serves a company that started over on its new
    books, and leaves its archives alone: it can neither list nor restore
    them. First check that no start-over is unfinished: every company is
    served (`openledger company list`), and no
    `data/ledgers/<name>/start-over.json` is left. 0.10.0 doesn't know that
    file and could serve the company on empty books.
  - Without the backup, an entry written on 0.11.0 and sent again to 0.10.0 is a
    second entry: 0.10.0 doesn't look past the time. A client's late retry can
    do that.

### To 0.10.0, the release with corrections (from 0.9.0)

- **An installed server:** `openledger upgrade --version 0.10.0`. The
  installer is unchanged since 0.9.0, so `--binary` alone works too.
- **Upgrade every server of a company before anyone edits or deletes an
  entry.** An edit or a delete adds ordinary transactions to the books (a
  reversal, and the corrected entry), which 0.9.0 accepts from a peer. But
  0.9.0 shows them as entries of their own: an edited entry is three entries
  there, and a deleted one two. While the corrections follow one another its
  balances stay right; when two servers change one entry before they sync,
  0.10.0 keeps one change and 0.9.0 counts both, so its balances are wrong.
- **One config key is added,** `p2p.peerDetails` in a company's `ledger.json`.
  `setPeerDetails` writes it; nothing needs setting by hand.
- **The bank server's `bank-inbox.json`** gains `returned` (the deletes of
  entries from the bank feed it has handled, so each is handled once) and
  `bankChanges` (what the bank later changed or withdrew). Nothing to do.
- **Clients:** some unusual GraphQL is now refused (CHANGELOG *Breaking*):
  `__typename` under an alias, a name over 128 bytes, query text over
  256 KiB. The web UI's queries are well within these limits.
- **Rolling back to 0.9.0:** follow *Rolling back* above, and restore the
  backup taken before the upgrade. First, on each server, clear every peer's
  details (`setPeerDetails`; clearing the last one removes the key), since
  0.9.0 refuses a `ledger.json` with `p2p.peerDetails` and doesn't serve that
  company. Then delete any `peerDetails` left in a `ledger.json` (a peer
  taken off the list by hand leaves its details) and in the config file, the
  `default` company's, which `setPeerDetails` doesn't change. Without the
  backup, 0.9.0 does start on what 0.10.0 wrote: the balances are right, but
  each correction shows as entries. And when 0.9.0 next writes the bank
  inbox's file, it drops `returned` and `bankChanges`. After going back up to
  0.10.0:
  - a bank withdrawal heard before isn't heard again, since the bank sends it
    once. Deleting that entry then puts its transaction back in the inbox;
  - a transaction the bank removed since a delete comes back to the inbox
    once.

### To 0.9.0 (from 0.8.0)

- **An installed server:** `openledger upgrade --version 0.9.0`. The
  installer is unchanged since 0.8.0, so `--binary` alone works too.
- **No config key** is added or changed.
- **Records are written as before:** a split bank transaction is one
  entry with a posting for each line, and each line's metadata is posting
  metadata, both of which every release since 0.6.0 accepts, from a peer
  too. So a mesh can be upgraded one node at a time; a 0.8.0 node only
  lacks the new queries, `lines` and the download.
- **No file of the node's changes format,** the bank node's included.
- **The books as a Beancount file:** `GET /ledgers/<name>/ledger.bean`,
  through the installer's proxy as it is, which forwards `/ledgers/*`. The
  `default` company's is at `/ledgers/default/ledger.bean` there;
  `/ledger.bean` answers on the node itself only. It is the file to give an
  accountant or to run `bean-check` on: the node's own `ledger.bean`, and a
  backup of it, still fail `bean-check` when an account was opened earlier
  (*To 0.8.0*).
- **Rolling back to 0.8.0:** follow *Rolling back* above. Nothing to undo
  first: 0.8.0 reads what 0.9.0 wrote, split entries included.

### To 0.8.0 (from 0.7.0)

- **An installed server:** `openledger upgrade --version 0.8.0`. The upgrade
  runs the 0.8.0 installer, fetched from the release, whose checks of
  `/health` through Caddy accept the status with or without the version.
  Nothing to do first. `--binary` alone runs the 0.7.0 installer already on
  the server, whose last check wants exactly `{"status":"ok"}`. A 0.8.0
  node also tells its version, so that upgrade stops at that check, with
  the node already on 0.8.0. Add `--installer` with 0.8.0's `install.sh`.
  A server stopped that way is put right by the same command, or by
  `--version 0.8.0`.
- **One config key is added,** `http.healthShowsVersion`, on by default:
  `/health` now tells a caller without a key the node's version. To keep
  the bare `{"status":"ok"}`, set `"http": { "healthShowsVersion": false }`
  once the node runs 0.8.0; 0.7.0 refuses a config that has the key.
- **Monitors:** `/health` without a key now answers with the status and
  the version alone, a loopback node's too; a node with auth off still
  tells everyone everything. A monitor that reads `heads` or
  `peers` must send `X-Api-Key`. A request past `http.requestTimeoutSeconds`
  is answered `504`, coded `REQUEST_TIMEOUT`, where 0.7.0 answered `408`,
  and its request-log line says `status=504`: an alert or a client that
  matched `408` or `cut_short=true` must match the new answer.
- **Records are written as before:** `openAccountEarlier` writes an `open`
  record, which every release since 0.1.0 accepts, from a peer too, so a
  mesh can be upgraded one node at a time. A 0.7.0 node only lacks the
  mutation. An account opened earlier has two `open` lines in the ledger
  file, and `bean-check` refuses the second, so the file, and a backup of
  it, no longer passes `bean-check` as it is.
- **No file of the node's changes format,** the bank node's included.
- **Rolling back to 0.7.0:** follow *Rolling back* above. 0.7.0 refuses
  `http.healthShowsVersion`: restoring the backup taken before the upgrade
  puts back the config without it (`openledger rollback` does), and a
  config kept instead must have it taken out.

### To 0.7.0 (from 0.6.0, or from 0.5.0)

0.6.0 was tagged but shipped no files: a server on 0.5.0 goes straight to
0.7.0, and *To 0.6.0* below applies to it too.

- **An installed server:** `openledger upgrade --version 0.7.0`. From 0.5.0,
  it brings 0.6.0's changes with it — the installer's (the node endpoint,
  off; a Caddy restart of a second or two) and the node's (rate limits per
  key, among others): read *To 0.6.0* first. From a 0.6.0 build, nothing in
  the installer changes.
- **No config key** is added or changed.
- **Records are written as before:** 0.7.0 writes no new kind, so a mesh
  can be upgraded one node at a time; a 0.6.0 node only lacks the new
  queries and fields.
- **On the node that holds a company's banks**, two of its own files (never
  replicated) gain fields: the bank inbox keeps each ignored transaction's
  details, so it can be put back, and each bank's description keeps its
  accounts' balances as Plaid last gave them. Nothing to do: 0.7.0 reads
  the files 0.6.0 and 0.5.0 wrote.
- **Each company request runs on a thread of its own** (the runtime's
  blocking pool), at most 256 at once on the node, so one long report no
  longer holds up the others. There is no setting for it. The request
  timeout (`http.requestTimeoutSeconds`) now ends a long read on time with
  `408`, where it used to answer late; a low timeout and heavy reports
  (a register with `subaccounts`, a balance sheet with a fiscal year start
  on large books) may need it raised.
- **Rolling back to a 0.6.0 build:** nothing to undo first. Following
  *Rolling back* above restores the backup taken before the upgrade, and
  nothing more happens. Where the bank node's files are kept instead, the
  0.6.0 build reads both and drops the new fields at its next write of
  each: a transaction ignored under 0.7.0 can then no longer be restored
  after upgrading again (`NO_DETAILS`), and the balances come back at the
  next connect or refresh, or for the accounts a sync lists. **To 0.5.0:** also *To 0.6.0*'s *Rolling back*.

### To 0.6.0, the release a web UI builds on (from 0.5.0)

Tagged on dee54ce with no release files: upgrade to 0.7.0 instead (above);
these notes apply to that upgrade from 0.5.0.

- **An installed server:** with 0.7.0, `openledger upgrade --version 0.7.0`
  (`--version 0.6.0` finds no files). Its
  installer adds `openledger node-endpoint` and the file it writes,
  `/opt/openledger/caddy/node-endpoint.caddy`, **off**: the node endpoint
  stays unreachable from outside until you turn it on (*The node endpoint
  in a browser*). The Caddyfile gains the line that imports it, so Caddy
  restarts once, for a second or two. A Caddyfile you edited is kept, and
  the installer's goes beside it as `Caddyfile.new`; take it, or add the
  `import` line yourself, before turning the endpoint on.
- **Rate limits count keys, not addresses:** a person or the operator key
  gets 120 GraphQL requests a minute on each company; requests without a
  valid key stay at 60 a minute per address. Change either with
  `http.rateLimit.perKey` and `http.rateLimit.perAddress` (10 to 6,000), or
  leave the config as it is: nothing else is needed.
- **Records are written as before, and new kinds join them:** labels,
  account metadata, the UI's own records and the fiscal year start are all
  `event`s, which 0.5.0 reads, signs and replicates like any other; entries
  may carry metadata, which 0.5.0 keeps. So a mesh can be upgraded one node
  at a time: a 0.5.0 node keeps every record and only lacks the new
  queries.
- **The balance sheet** shows a computed `Equity:Net-Income` in a real
  account of that name's row, if the books have one, instead of beside it;
  and splits it at the fiscal year once an admin sets a start.
- **Rolling back:**
  - Take `http.rateLimit` out of the config first: 0.5.0 refuses a key it
    does not know.
  - 0.5.0's Caddyfile does not import the node endpoint's file, so the
    endpoint stops being served whatever the file says.
  - The records 0.6.0 wrote stay in the books. 0.5.0 replicates them but
    neither shows the label, account metadata or fiscal year start nor
    lists the UI's records; upgrading again shows them as they were.

### To 0.5.0, the release with node logs (from 0.4.0)

- **An installed server:** `openledger upgrade --version 0.5.0`. It runs
  0.5.0's installer, which adds `openledger logs` and `openledger
  request-log` and builds an image that sets no `RUST_LOG` (L-159), so the
  node's own filter keeps a stranger's failed handshakes out of the log.
  `--binary` alone runs the 0.4.0 installer, whose image still sets
  `RUST_LOG=info`: add `--installer` with 0.5.0's `install.sh`. A server
  already upgraded that way is put right by the same command: 0.5.0's
  installer names the image by its definition too, so it builds a new one
  rather than keep the one 0.4.0's installer built: the upgrade lists
  `image openledger/gl-node:… (gl-node 0.5.0, …)`, not `(unchanged)`. That
  run is an upgrade of its own, so `openledger rollback` afterwards goes
  back to the run before it — the 0.5.0 binary in 0.4.0's installer's image
  — not to 0.4.0 (it keeps one step only): to go back to 0.4.0 from there,
  follow *Rolling back* by hand, with the backup taken before the first
  upgrade.
- **The log grows:** every HTTP request writes a line, strangers' and
  `/health` included. `openledger request-log key-holders` keeps only the
  requests a key let through; `off` none (README *Request log*).
- **The log's bytes change:** no colour codes when the output is not a
  terminal (`docker logs`, a file, a log shipper). Anything that parsed the
  escape codes must stop expecting them.
- **Nothing else changes:** no config key, and records are written as
  before, so a mesh can be upgraded one node at a time.
- **Rolling back:** nothing to undo first. A `RUST_LOG` line that
  `openledger request-log` wrote to `/opt/openledger/env` stays, and 0.4.0
  reads it as an ordinary filter; 0.4.0's installer puts back its own
  `openledger` command, without `logs` and `request-log`, so remove that line
  by hand if you want it gone. With no such line, 0.4.0's image sets
  `RUST_LOG=info` again, and L-159 is back until the next upgrade.

### To 0.4.0, the release with bank feeds (from 0.3.0)

- **An installed server:** `openledger upgrade --version 0.4.0`. It runs
  0.4.0's installer, which writes `/opt/openledger/secrets.env` (the key bank
  tokens are encrypted under, and commented lines for the Plaid credentials)
  and gives the node it as a second environment file. An upgrade is refused
  while `compose.yml` differs from what the installer wrote: undo an edit
  first. `--binary` alone runs the old installer and writes neither.
- **Nothing changes until a company turns Plaid on:** no config key is
  required, and records are written as before, so the mesh's other nodes
  read what an upgraded node writes. *Bank connections (Plaid)* says how to
  turn it on, and on which node.
- **Rolling back:** 0.3.0 refuses a config with a `plaid` section, so remove
  it first. Disconnect the company's banks before, or remove them in the
  Plaid Dashboard: 0.3.0 does not know them, and they stay live at Plaid.
  The bank-feed inbox (`bank-inbox.json`) and the tokens (`secrets.json`) are
  left in the company's folder, unread.

### To 0.3.0, the release with the installer (from 0.2.0)

- **Before the swap:** a node whose config has `tls.mode: "terminated"` or a
  `trustedProxies` entry is now held to the public rules whatever its bind —
  auth on, its key in `auth.apiKey` or `GL_NODE_API_KEY` (not the generated
  `data/api.key`), a non-empty `allowedHosts`, GraphiQL off — and 0.3.0
  refuses at boot a config that breaks one, naming it. Fix the config first:
  0.2.0 accepts the fixed one too. Its `/health` then answers a caller
  without a key `{"status":"ok"}` and nothing more.
- **No config key is new,** so rolling back needs no config edit; a company
  added with `ledger add --new-mesh` or joined by invitation has a
  `ledger.json` 0.2.0 reads.
- **A server set up by hand stays one:** the installer is for fresh servers.
  To move a company onto one, by invitation (*Joining a second server*):
  1. On the old node, upgrade to 0.3.0 (invitations are new in it). The
     company must be a folder in `ledgersDir` (*Adding a company*), with
     signing and P2P on and a fixed `p2p.listenPort`, reachable on that UDP
     port from the new server: `invite` refuses the config file's own ledger
     (`default`), and moving that one into a folder is not described here.
  2. Install the new server, then `gl-node ledger invite NAME --address HOST`
     on the old node (`HOST` how the new server reaches it), `openledger
     join` on the new one, and `gl-node ledger accept -` on **every** server
     already in the company's mesh — each on 0.3.0, or with the new node added
     to its `bootstrapEndpointIds` and `peerAddresses` by hand.
  3. A mesh without a relay of its own (`relayMode: "n0"`) passes none on:
     the servers reach each other at their direct addresses only.
  4. Retire the old node once the new one has caught up (`{ verify {
     nodesChecked } }` the same on both).

  Not yet rehearsed from a hand-built server.

### To 0.2.0, the release with several ledgers (from 0.1.0)

- **At the swap:** a `ledgerPath` inside `./data/ledgers` (the default of the
  new `ledgersDir`) is refused at boot. Such a node sets `ledgersDir`
  elsewhere in the same step (step 3 of *Upgrading*), or moves its ledger
  first. The other new keys — `ledgersDir`, `maxLedgers`,
  `http.maxRequestsPerLedger` — are each node's own and can be set at its
  swap too; the production template sets `ledgersDir: "/data/ledgers"`.
- **After:** nothing changes until a folder appears in `ledgersDir`; the
  config file's ledger is `default`, at `/graphql` as before. Give a
  container `stop_grace_period: 60s` (*Sizing a node with several ledgers*);
  the compose stack has it. `gl-node ledger`, `gl-node user` and
  `gl-node --node-id` are new in this release.
- **Rolling back with companies added:** 0.1.0 serves the config file's ledger
  only, and refuses a config with keys it does not know: remove the keys above.
  The folders in `ledgersDir` are left as they are, not served, and served
  again once the node is upgraded again; their other nodes keep their books
  meanwhile.

## People and keys

Each person who uses the API gets a key of their own, with a role: `read`,
`write` or `admin` (README, *Using Auth* and *People and keys*). Grants live in
the ledger and replicate, so a key issued on one node works on every node of
the mesh. Keep the operator key (`GL_NODE_API_KEY`) to yourself; give people
their own.

**Before the first grant.** People's keys need signing on (every mesh signs)
and auth on. To keep grants on chosen nodes only, list them in
`auth.adminNodes` (their EndpointIds, the same list on every node): grants
written on any other node then count nowhere, and that node refuses them with
`NOT_AN_ADMIN_NODE`.

**Commands.** On an admin node, as the node's user (in Docker,
`docker exec <container> gl-node …`):

| Task | Command |
|---|---|
| Give someone access | `gl-node user add --name "Ana Ruiz" --role write [--expires 2026-12-31]` |
| See who has access | `gl-node user list` |
| Change a role, or replace a lost or leaked key | `gl-node user add --user <id> --role <role>`: a new key; the old one stops working |
| Fix a name | `gl-node user rename <id> --name "…"` |
| End someone's access | `gl-node user revoke <id>` |

`user add` prints the key **once**; the node keeps only its hash. Hand it over
on a channel you trust, never in the same message as the node's address. If
`user add` gives no answer (a timeout), run `user list` before trying again: a
second `add --name` makes a second person.

**Expiry** is checked by each node on its own clock: the key works through
the expiry day (UTC) and not after. An auditor's or a contractor's key should
have one.

**Revocation is final.** A revoked user id never comes back, even through a
key rotation another node made at the same time; give the person a new
`user add` if they return. A revoke reaches each node as fast as replication
does — seconds on a healthy mesh. **A node cut off from the mesh honours a
revoked key until it hears of the revoke.** For a leaked admin key, revoke it
and check that every node is replicating (*What to watch*, *Replication*);
stop any node you cannot reach until it has caught up.

**What the books show.** Access records are part of the ledger: anyone given
the `.bean` (an auditor, an export, a backup) sees user ids, names, roles,
expiry dates and key hashes, never a key. Every transaction, `open` and
`close` a person enters carries their user id (`entered-by`), and the journal
shows who entered each entry by name. Writes made with the operator key carry
none, and an entry typed into the `.bean` may not carry one (it is refused).

## The node endpoint in a browser

A company's endpoint, `https://DOMAIN/ledgers/acme/graphql`, takes each
person's own key. The node endpoint, `https://DOMAIN/node/graphql`, takes the
operator key only: it lists the companies and adds, removes and restarts them
(README, *Several ledgers*). The installer leaves it off, so only
the `openledger` command on the server can do those things. A UI that adds
companies itself needs it on: `sudo openledger node-endpoint on`.

**What turning it on means.** The operator key is admin of every company on
the server. Typed into a browser, it is as safe as that browser: the UI's page
holds it while you use it, and so can anything else that runs in that page,
such as an extension or a script injected into the page. Whoever gets the key
has every company's books. So:

- **Keep the key to one browser profile**, with no extensions, used for this
  only, and sign out of the UI when you are done.
- **Use a person's own key for one company's work.** `openledger person add
  acme --name … --role admin` gives an admin key for `acme` alone. The
  operator key is for adding and removing companies.
- **Limit it to your address** where you have a fixed one: `openledger
  node-endpoint on --from 203.0.113.7` (as many `--from` as you need, an
  address or a range such as `198.51.100.0/24` or `2001:db8::/32`). Anything
  else gets the same `404` as any other path. `on` again replaces the list;
  `on` with no `--from` opens it to any address.
- **Turn it off when no one needs it:** `openledger node-endpoint off`. The
  companies' endpoints are not affected.

Turning it on or off restarts Caddy (a second or two of HTTPS). The node and
its companies keep running, and if Caddy does not come up with the new
setting, the command puts the old one back. An upgrade or another installer
run keeps the setting. `openledger status` shows it. A rollback to a release
from before the node endpoint (0.5.0 or earlier) stops serving it, whatever
the file says, because that release's Caddyfile does not import it; upgrading
again serves it as set.

**If the operator key may have leaked**, turn the node endpoint off and give
the node a new key. Put a new one in `/opt/openledger/env`, then recreate the
node. The key is made and written inside root's shell by its own `printf`, so
it is never on a command line, where `sudo` would log it and `ps` show it, and
never in a file anyone else can read:

```bash
sudo openledger node-endpoint off
sudo bash -c 'umask 077
  new=$(od -An -tx1 -N32 /dev/urandom | tr -d " \n")
  env=/opt/openledger/env
  while IFS= read -r line; do
    case "$line" in
      GL_NODE_API_KEY=*) printf "GL_NODE_API_KEY=%s\n" "$new" ;;
      *) printf "%s\n" "$line" ;;
    esac
  done < "$env" > "$env.new" && mv "$env.new" "$env"'
sudo docker compose -f /opt/openledger/compose.yml up -d node
sudo openledger key    # the new key: keep it, as at install
```

The old key stops working when the node restarts. People's own keys are not
affected.

## Adding a company

Each company is a ledger of its own (README, *Several ledgers*), added and
removed while the node runs, as the node's user:

1. **Its settings.** Write the company's `ledger.json`: a fresh `meshId`
   (`uuidgen`) and `swarmTopic`, the mesh's relay, and the other nodes of its
   mesh in `bootstrapEndpointIds` (empty for the first node).
2. **Add it:** `gl-node ledger add acme --settings acme.json`. It prints the
   ledger's node id; give it to the other nodes of the company's mesh for their
   `bootstrapEndpointIds`, and back up `data/ledgers/acme/iroh.secret` apart,
   as you do the node's key.
3. **Its people:** `gl-node user --ledger acme add --name "…" --role admin`.
   Clients use `/ledgers/acme/graphql`.

To change a company's settings, edit its `ledger.json` and run `gl-node
ledger restart acme`; settings that are refused leave it serving as it was.
`gl-node ledger list` shows every ledger, and why one is not served.

**When a company leaves**, `gl-node ledger remove acme` stops its ledger —
requests already running finish, the journal is folded in — and moves its
folder to `data/ledgers/.removed/acme-<UTC time>/`. Its books and key stay
there; nothing is deleted. Keep the folder (and its backups) for as long as
your retention rules require, then delete it yourself. On the company's other
nodes, take this node's id out of `bootstrapEndpointIds`. To bring a company
back, move its folder back into `data/ledgers/` and run `gl-node ledger
restart <name>`.

If a command gives no answer (a timeout, `http.requestTimeoutSeconds`), the
change still runs to the end on the node: run `gl-node ledger list` before
trying again. A node that crashed in the middle of an add can leave a
`data/ledgers/.adding-<name>-…` folder; it was never served, no boot reads
it, and it can be deleted.

## Starting a company over

A company whose books went wrong, or that was set up to try things out, can
start again on empty books without being added again. Its people keep their
keys, and its old books go into an archive you can put back (README,
*Starting a company over*).

1. **Choose the server.** If the company's banks are connected, use the server
   that holds them: only it can remove them or fetch their history again.
2. **Choose what to keep** with `--keep`:

   | `--keep` | Accounts | Bank connections |
   |---|---|---|
   | `clean-slate` | none | removed |
   | `keep-accounts` | those open now | removed |
   | `fetch-again` | those open now | kept, and their history fetched again into the bank inbox |
   | `drop-bank-accounts` | those open now, except the ones a bank is connected to | removed |

   Removing a bank connection is **for good**: it is removed at Plaid, and
   restoring the archive doesn't bring it back. The bank must be connected
   again. So the command refuses, and names the banks, until you add
   `--remove-banks`.
3. **Start over:** `openledger company start-over acme --keep keep-accounts`,
   and type the company's name. It prints the archive's name and the
   company's new node id. The company is away for a moment; the others keep
   serving.
4. **The company's other servers** stay on the old books, and nothing passes
   between the old and the new. People who use them still see the old books,
   and someone you revoke here can still sign in there, until you revoke them
   there too. To bring each one into the new books:
   - there, disconnect any banks it holds (`disconnectBank`), then
     `openledger company remove acme` (its folder moves to
     `ledgers/.removed/`, nothing deleted);
   - then invite it as a new server (*Joining a second server*).

**To put the old books back:** `openledger company archives acme` lists the
archives, and `openledger company restore acme ARCHIVE` puts one back. The
books in use go into an archive first, so a restore can be undone too. The
servers that stayed on the old books sync with this one again on their own,
and what they changed meanwhile counts, people included. A server you had
moved to the new books doesn't: there, remove the company, move its old
folder back to `ledgers/acme/`, and run `openledger company restart acme`. Of
the two `ledgers/.removed/acme-<UTC time>/` folders it then has, the old
books are in the earlier one.

**Archives take disk space,** here and in every backup, until you delete them:
`openledger company archives acme` shows each one's size. To keep books to
read, or for an accountant, `openledger company archive-file acme ARCHIVE
--clean > acme-old.bean` before you delete them. That file can't be restored:
to be able to, keep a copy of the archive's whole folder,
`data/ledgers/acme/archives/ARCHIVE/`, as safe as a backup (it holds a node
key).

**If the command says the request ran past its limit,** the node is still at
work: removing banks at Plaid can take a while. `openledger company archives
acme` waits for it, and may run past the limit too; ask again until it
answers. A new archive means the start-over went through. Without one it was
refused, and `openledger logs` says why.

**If the server stops half-way,** the node finishes the start-over when it
next starts, before it serves the company; if the company isn't served,
`openledger company restart acme` tries again. There is one exception: a stop
while banks are still being removed. The company is then on its old books,
without the banks removed so far. Run the command again.

**A backup from before a start-over** has the company on its old books.
Restoring by hand, put back the company's whole folder from the backup,
`ledger.json` and `iroh.secret` included: the old books don't go with the new
mesh and key. The backup also still lists the banks the start-over removed,
whose syncs then fail: disconnect them (`disconnectBank`) and connect them
again.

Without the installer, the same commands are `gl-node ledger start-over`,
`archives`, `restore`, `archive-file` and `delete-archive`.

## A closing date no admin can move

Each move of a company's closing date (`setClosingDate`, 023) carries a
`closing-order`, and the highest order stands. A move whose order is the
highest there is (9007199254740992, the clock's ceiling) can't be
followed: every later `setClosingDate` answers `INVALID_INPUT`, "no later
one can follow it", and the books stay closed through that move's date
on every server. Only a server of the company, with its own key, or an
operator typing into a `.bean` can write such a record; the servers'
own moves take the next order, far below it.

Taking it out of one server's file isn't enough: the others send it
back. Stop every server of the company, take the record (the `event
"openledger-books-closed"` with that `closing-order`, and its metadata
lines) out of each one's `.bean`, and start them again. The closing date
is then the one the remaining moves say; an admin can move it at once.
Back up every `.bean` first (*Backups*).

## Bank connections (Plaid)

A company's banks are connected on **one** node of its mesh (README, *Bank
connections (Plaid)*): the one that will hold their access tokens.

**Whose Plaid account.** The Plaid credentials belong to a Plaid account,
and whoever holds it answers to Plaid for every bank connected with it. The
hosted service's account goes only on the hosted service's own servers:
companies and accountants apply to it, and it turns bank feeds on for them
there; their other nodes — a self-hosted server, a desk machine — get the
imported entries through the mesh and never hold the credentials or a bank
token. An operator with a Plaid account of their own may put it on their own
node instead. Any other node leaves both Plaid lines out. A node holds one
account, in one environment: its Plaid companies all use the same
`plaid.environment`. `openledger company add` and `restart` refuse a company
set to the other one, naming the company it clashes with — one whose folder
is there but is not served counts too. At boot the config file's company comes
first, then the folders by name; a later one in the other environment is not
served, and the node's log says why. Demo companies in Plaid's sandbox
therefore need a node of their own, apart from real ones.

**Moving a node from sandbox to production.** Set `"environment":
"production"` in every Plaid company's `ledger.json`, put the production
secret in `secrets.env`, then `docker compose -f /opt/openledger/compose.yml
up -d` so the node restarts and reads both: a company restarted on its own is
refused while the others are still sandbox, and the secret is read only at
start. Disconnect the sandbox banks first (`disconnectBank`): a production
node refuses a sandbox token untouched (`PLAID_ENVIRONMENT`), so it could no
longer remove them, and the company could not be removed while they are
listed. Then connect the real banks.

1. **The credentials.** In `/opt/openledger/secrets.env` on that server, fill
   in `GL_NODE_PLAID_CLIENT_ID` and `GL_NODE_PLAID_SECRET` (the sandbox secret
   for `"environment": "sandbox"`, the production one for production), then
   `docker compose -f /opt/openledger/compose.yml up -d` so the node reads
   them. The installer wrote `GL_NODE_SECRETS_KEY` there already; never
   change it while banks are connected. If you edited `compose.yml`, the
   installer left its version as `compose.yml.new`: take its two `env_file`
   lines into yours, or the node never reads `secrets.env`.
2. **The company.** Add `"plaid": { "enabled": true, "environment":
   "production" }` to its
   `/var/lib/openledger/data/ledgers/<name>/ledger.json` on that server only, and `sudo
   openledger company restart acme`. A company that does not start is listed
   as not served; `docker logs openledger-node` says why (a missing variable, a
   store the key does not open).
3. **Disconnect before removing.** `openledger company remove` refuses a
   company with banks connected (`BANKS_CONNECTED`): disconnect them first
   through the client app (`disconnectBank`).

**Keep a copy of `secrets.env` off the server**, as safe as the backups but
apart from them. Backups leave it out on purpose: a stolen backup then holds
the encrypted tokens and not the key. The cost is on a new server: a restore
there brings the companies' `secrets.json` back but not the key, so copy the
saved `secrets.env` into `/opt/openledger/` **before** installing (*Backups,
restore, upgrade and rollback*, Restore). Without it, the companies with banks
are not served: remove their banks in the Plaid
Dashboard, move each `data/ledgers/<name>/secrets.json` aside, restart the
company, and connect the banks again (README, *A lost key or another Plaid
account*). A restore on the same server keeps the key it has.

**Restores and rollbacks move the current data aside**, and with it the token
of every bank connected since that backup or upgrade: the bank stays live at
Plaid while the restored node does not list it. Disconnect such banks first,
or remove them in the Plaid Dashboard, before deleting the moved-aside data.

Stopping the node waits for a bank connect or disconnect under way, up to
about 90 s when Plaid is slow; `docker stop` gives the node 60 s, then kills
it. The journal keeps the books whole, but a bank connect killed between
Plaid's answer and the store can leave a bank live at Plaid that this node
does not list: after a forced stop, compare the Plaid Dashboard with
`connectedBanks`.

## Sizing a node with several ledgers

A node can serve up to 100 ledgers (README, *Several ledgers*). What limits it
is memory: every ledger's history lives in memory while the node runs.

| Per ledger | Memory |
|---|---|
| Empty | about 1 MiB |
| 10,000 entries | about 45 MiB |
| 100,000 entries | about 450 MiB (estimated from the above) |
| 120,000 entries, booted | about 1.1 GiB, the boot's share included (measured, 0.9.0 and 0.10.0 alike) |

Booting adds memory that stays with the process: ledgers start in parallel, up
to one per core, and each start uses about as much again as its ledger. On a
2-core server that is about two ledgers' worth; on 10 cores, ten. A 2-core,
2 GiB server holds about 35 ledgers of 10,000 entries. These are measurements
of one build on one machine
(`docs/build-log/003-multi-ledger-node/notes/measurements.md`); check yours
with `scripts/measure_ledgers.sh`. One ledger of 120,000 entries boots in
7.4–7.8 s on 10 cores, 0.9.0 and 0.10.0 alike, and in 4.7 s when restarted
after 1,000 corrections. An edit or a delete takes about 33 ms there. A journal page, a register and a year's income
statement each answer in 0.2 s or less (014 unit 5, `--edits 1000`).

- **An import** (017, `cargo xtask measure-imports`, one build on one
  machine, 10 cores): 50,000 entries are read and staged in 0.6 s (1 s for
  a 29 MiB file), and the company's other requests wait that long at the
  most (0.3 to 0.5 s measured). While it is read the node holds about
  210 MiB more for a 4 MiB file and 350 MiB for a 29 MiB one. Approving
  takes 0.1 s for each 2,000 entries, on books of 50,000 entries too, and
  undoing 2,000 as much. Approved, the entries are the books' like any
  others, and heavier in memory than typed ones, about 11 to 14 MiB per
  1,000: 50,000 add 0.5 to 0.7 GiB while the node runs. They count toward
  the books' 64 MiB too: 50,000 short entries are 15 MiB of it, 50,000 long
  ones (600 characters each) half.
- **Bank statements** (017): booking 200 rows in one call takes about 0.9 s
  (each entry is written to disk on its own), 1 s once the books hold
  150,000 such entries. The statements' file grows by about 200 bytes for
  every row ever uploaded, 28 MiB at 150,000 rows, and with it an upload of
  5,000 rows (0.1 s at first, 0.2 s then), a page of Pending and the list
  of uploads (under 0.1 s each). The books fill first: at 64 MiB they held
  some 160,000 entries booked from statements, in 1.8 GiB of memory, and
  the next booking was refused (`RESOURCE_LIMIT_EXCEEDED`), its row left
  waiting. The statements' own 64 MiB would be some 330,000 rows. Since
  0.12.0 the file keeps what each row said (021), about 60 bytes more a
  row: at 25,000 rows it was 6.1 MiB where 0.11.0's was 4.7 MiB, so the
  64 MiB would be some 260,000 rows. On the same run an upload of 5,000
  rows took 0.21 s (0.20 s on 0.11.0), a booking call 0.91 s (0.88 s),
  and a page of Pending with its possible duplicates 0.05 s (0.03 s).
- **Suggested matches** (018, `cargo xtask measure-imports --entries 0
  --existing 50000 --pending-rows 5000`, one build on one machine, 10
  cores): on books of 50,000 entries with 5,000 rows waiting, each alike a
  hundred entries of the books, a page of 200 rows with its suggestions
  answers in 0.02 s and one of 1,000 rows in 0.08 s (0.01 s without
  them); the rows that have a suggestion, worked out for all 5,000, in
  0.04 s; and a row's candidates, searched or not, in 0.01 s. One call
  sent a page's 200 rows, each with the first entry it was suggested, and
  took 0.9 s: 106 were matched, each an edit written to disk on its own,
  and 94 refused, their entry having gone to a row alike. The node's
  memory rose by 30 MiB over the 467 MiB it booted with.
- **Cleared marks** (019, `cargo xtask measure-imports --entries 0
  --existing 50000 --cleared-lines 20000`, one build on one machine, 10
  cores): on books of 50,000 entries, a call of `setCleared` that marks
  1,000 lines answers in 0.01 s, and so does one that marks the 999 lines
  one entry has on the account. A page of the bank account's register
  answers in 0.03 s for 100 rows and 0.04 s for 1,000, with each row's
  status or without it; a page of 100 of the cleared rows with their
  total (20,000 of the 50,000), or of the others, in 0.06 s; and the 999
  rows of the one entry in 0.04 s. The node's memory was 467 MiB at boot
  and 707 MiB at its highest. A run that marked 1,000 lines in place of
  20,000 reached 612 MiB, so most of the rise is there with few marks
  too; the runs don't say what it is due to.
- **Reconciling** (020, the same command with `--reconcile`, one build on
  one machine, 10 cores): on books of 50,000 entries with 20,000 lines of
  the bank account ticked, `reconciling` answers in 0.05 s, for where the
  account stands and with a statement's sums, 999 lines left out.
  `reconcileAccount` finishes that statement of 20,000 lines in 0.08 s,
  and the books' file then holds its 20 records. A page of 100 of the
  register's reconciled rows with their total, or of the others, answers
  in 0.07 s. The node's memory was 471 MiB at boot, 725 MiB at its
  highest while the lines were ticked and the register read, and 771 MiB
  while the statement was finished and read; started again on those
  books it was 504 MiB. The books' file was 15.1 MiB. Of four runs three
  gave these figures within a few MiB, and one peaked at 535 and 544 MiB
  with the same times; the runs don't say what the difference is due to.
- **Undoing and history** (022, the same command with `--history`, one
  build on one machine, 10 cores, on a day when 020's own build gave
  times about twice those above, 0.11 s for `reconciling` and 0.17 s to
  finish): after that statement of 20,000 lines, `undoReconciliation`
  answers in 0.01 s and the statement is finished again in 0.17 s, its
  lines then on two reconciliations. A call that sets back 1,000 lines
  takes 0.03 s, and one that voids 100 entries 0.03 s. A page of 1,000
  of a report's lines and of its changes, with `changedSince`, answers
  in 0.15 s for the reconciliation standing (2,000 changes) and in
  0.16 s for the one undone (20,000 changes, one for each line: 18,000
  reconciled again, 1,000 set back, 1,000 voided), its last pages as
  quickly. With 118 statements of a day each after them, the account's
  120 reconciliations, each with `changedSince`, answer in 0.17 to
  0.19 s, and in 0.01 s without it; `lastStatements` over 101 accounts
  with `changedSince` in 0.01 s. Of three runs, the node's memory peaked
  at 571 and 573 MiB in two while this ran and at 815 MiB in the other,
  with the same times, and was 558 to 577 MiB at its end; the earlier
  phases' peaks differed as much between the runs.
- **Closed periods** (023, `cargo xtask measure-imports --entries 0
  --existing 50000 --closed N`, one build on one machine, 10 cores): on
  books of 50,000 entries a write takes 5.8 to 5.9 ms with the books open
  and 5.9 ms once they are closed (the median of 200 each), and one
  refused for its date 0.8 to 1.6 ms; `setClosingDate` 0.01 s. With
  5,000 changes made in a closed period (entries typed into the file
  with the close's time, which the node takes on its restart with clocks
  past the close), `closedPeriodExceptionCount` and a page
  of 100 answer in 0.02 s, first page or last, and all 5,000 rows in
  0.08 s (three runs, alike). With 50,000 (one run), the count and a
  page of 100 answer in 0.11 s and a page of 10,000 in 0.24 s, and the
  node restarted on those books uses 948 MiB, against 497 MiB with
  5,000: each change is an entry of the books.
- **Open files:** allow at least 4,096 (`ulimit -n`; systemd `LimitNOFILE`).
  A ledger with P2P uses about 5, and every HTTP connection one more.
- **Boot:** the config file's ledger starts first, then the others in
  parallel; 30 ledgers of 10,000 entries each served all of them 5 s after
  start on 10 cores. Give a container's health check a start period of at
  least 30 s, more for a large node on few cores.
- **Stop:** every ledger compacts its journal on the way out, all at once —
  about a second for 30 busy ledgers on 10 cores. A large node on few cores
  can need longer than `docker stop`'s 10 s: set `stop_grace_period: 60s`.
  If the stop is cut short, nothing is lost: the journal is intact and the
  next boot folds it in.
- **A busy ledger** answers `503 LEDGER_BUSY` (with `Retry-After: 1`) past
  `http.maxRequestsPerLedger` requests at once (default 64); the node's other
  ledgers are not slowed. A slot is taken only after the key check, so only
  that ledger's own callers can fill its slots — a person with a read key
  among them, until the request timeout. Clients should retry; each retry
  still counts against the rate limit below.
- **The rate limit is per key and ledger** (011 unit 2c): a person, or the
  operator key, gets `http.rateLimit.perKey` GraphQL requests a minute
  (default 120) on each ledger, whatever address they come from, so the
  people of one office do not share a budget, and an accountant's app
  working across forty companies has forty. Requests naming a ledger the
  node does not serve, and any request without a key that ledger accepts,
  share one strangers' budget per address (`http.rateLimit.perAddress`,
  default 60), so trying made-up names gains nothing. On a node with auth
  off, every caller is counted per address. Both settings take `10` to
  `6000`; past either the answer is `429 RATE_LIMITED`.
  `/health` keeps one node-wide budget per client (120 a minute). A flood from
  more than 65,536 addresses in a minute leaves new strangers sharing one
  budget until it ends (the log says so); people with keys are counted by
  who they are, so the flood does not touch their budgets.

## What to watch

`GET /health` answers liveness (the Docker image's `HEALTHCHECK` runs
`gl-node --health-check`). Beyond it, alert on these log lines; each needs a
person, and each warning says what to do.

**The ledger:**

| Log line starts with | Meaning |
|---|---|
| `this node booted with ledger records quarantined` | Records in the file are held out of the ledger (not served, in no balance). The per-record warnings before it give each one's reason and repair. |
| `ledger records QUARANTINED` / `quarantining a ledger record` | The same, from the signature check or the served-set rule. |
| `EVERY signature this node checked failed` | Almost always a wrong `p2p.meshId` or node key, not damage. API writes are refused until it is fixed; fix the config or key first and repair nothing. |
| `the ledger history carries a lamport gap` / `the ledger history has no single lamport gap` | A new node may not be able to join this mesh by normal sync; the warning names the join procedure (`p2p.joinFrom`). |

**Replication** — a node that has stopped exchanging with its peers still
answers `/health` and serves its own writes:

| Log line starts with | Meaning |
|---|---|
| `anti-entropy connect failed` | This node cannot reach a peer. Once is a blip; every interval for one peer means that peer is down or unreachable. |
| `rejected ALPN supply: signature` / `rejected ALPN supply: author not allowlisted` | A peer sent records this node refuses — a `meshId` or allowlist mismatch between the two, or a misbehaving peer. |
| `orphan buffer full` | Records arrive faster than their parents, or a peer floods; replication from it is stalling. |
| `failed to persist ALPN supply batch` | Records from a peer could not be written to disk (disk full, permissions). |

Any `ERROR` line, and a node that restarts repeatedly, need a person too. Set
`RUST_LOG` only if you keep `iroh::protocol=error` in it (README, *Log volume on
a public bind*), and rotate logs.

**Requests** — the node writes one line per HTTP request, target `http`
(`http::stranger` for one no key let through to GraphQL, and every `/health`)
(README, *Request log*): who asked, for which company, what it answered and
how long it took; `openledger logs --http` shows them, `--tail` as they
come. A request line at `WARN` is a **refused or failed request** (a wrong
key, a 429, a busy ledger's 503), **not a fault of the node**: an
alert on warnings should leave out both targets (in a log shipper, lines
with ` WARN http: ` or ` WARN http::stranger: `), or every stranger's wrong
key pages someone. `openledger logs --http --no-strangers` shows only key
holders' requests; `openledger request-log key-holders` stops the node
writing strangers' lines at all (`off`: every request line), and
`openledger request-log on` brings them back. It writes the `RUST_LOG` line
in `/opt/openledger/env` (the installer keeps the file as it is) and restarts
the node. It changes nothing if `env` or `secrets.env` holds a `RUST_LOG` it
did not write, in any form: edit that by hand. It refuses while a restore,
rollback or upgrade is unfinished. For
alerts, watch
for many `status=503` lines for one ledger (it is busy: raise
`http.maxRequestsPerLedger` or find the caller) and `status=5xx` lines from
key holders. A line with `cut_short=true` is a request whose answer was
never sent (a client that hung up), and one with `status=504` a request
that ran past `http.requestTimeoutSeconds` (0.7.0 and older log it as
`cut_short=true`, and a key holder's as a stranger's line, hidden by
`--no-strangers` and `key-holders`); a posting may still have landed in
either, so check the books before telling a client it failed. The lines
carry client addresses and user ids, and stay as long as the log's rotation
keeps them (on an installed server, Docker's: 10 MB × 5 files), readable by
root. Every request writes one, a stranger's and Docker's health check (one
every 30 s) included, with no cap: a flood of requests can rotate the older
lines away within minutes (README, *Request log*).
