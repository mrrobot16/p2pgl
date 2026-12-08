//! The servers a company syncs with, as a person would know them
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 15): the `meshPeers` query.
//!
//! Every peer of `p2p.bootstrapEndpointIds` is listed, connected or not, so a
//! server that goes down shows as down. Its name and web address are the ones
//! this server's operator gave it (`p2p.peerDetails`, set with the node
//! endpoint's `setPeerDetails`), never the peer's own claim: a compromised
//! peer could claim an address that collects people's keys.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use async_graphql::SimpleObject;
use iroh::{EndpointId, RelayUrl};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::PeerToPeerConfiguration;
use crate::ledger_admin::{refused, Refusal};

/// How many sync intervals a peer may stay silent and still count as
/// connected: one missed round is ordinary, three are not.
const CONNECTED_INTERVALS: u32 = 3;

/// The longest host name DNS allows.
const MAXIMUM_HOST_CHARS: usize = 253;

/// What this server's operator calls a peer: a value of `p2p.peerDetails`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PeerDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where its API is served: `https://host[:port]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_address: Option<String>,
}

impl PeerDetails {
    /// The details as given, each without the spaces around it and an empty
    /// one left out, or why one of them cannot be kept.
    pub fn checked(name: Option<&str>, web_address: Option<&str>) -> Result<Self, String> {
        let given = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let name = given(name);
        if name
            .as_deref()
            .is_some_and(|name| !crate::access_list::is_valid_name(name))
        {
            return Err(format!(
                "a peer's name must be 1 to {} characters with no control or invisible characters",
                crate::access_list::MAXIMUM_NAME_CHARS
            ));
        }
        Ok(PeerDetails {
            name,
            web_address: given(web_address)
                .map(|address| checked_web_address(&address))
                .transpose()?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.web_address.is_none()
    }
}

/// `text` as `https://host[:port]`, or `http` on this machine alone: a UI may
/// make a link of it, and people's keys go where it points. Nothing else is
/// kept, and the refusal never repeats the value, which may hold a password.
fn checked_web_address(text: &str) -> Result<String, String> {
    let refusal = || {
        "a peer's web address must be https://host or https://host:port, with no user info, path, query or fragment (http only for localhost)"
            .to_owned()
    };
    let url = text.parse::<RelayUrl>().map_err(|_| refusal())?;
    let host = url
        .host_str()
        .map(|host| host.strip_suffix('.').unwrap_or(host))
        .filter(|host| (1..=MAXIMUM_HOST_CHARS).contains(&host.len()))
        .ok_or_else(refusal)?;
    let on_this_machine = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    let scheme_allowed = match url.scheme() {
        "https" => true,
        "http" => on_this_machine,
        _ => false,
    };
    if !scheme_allowed
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return Err(refusal());
    }
    let kept = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    // Read again at every load, so it must read as the host just checked:
    // `0x7f.1..`, a name, is `0x7f.1.` without a dot, which reads as 127.0.0.1.
    let read_again = kept.parse::<RelayUrl>().map_err(|_| refusal())?;
    if read_again.host_str() != Some(host) {
        return Err(refusal());
    }
    Ok(kept)
}

/// `p2p.peerDetails`, checked, by peer. An entry for a peer
/// `bootstrapEndpointIds` does not list is fine here, and passed over by
/// [`MeshPeers::new`]: a forgotten name must not stop a company.
pub fn parse_details(
    configured: &BTreeMap<String, PeerDetails>,
) -> Result<BTreeMap<EndpointId, PeerDetails>, String> {
    let mut details = BTreeMap::new();
    for (peer, given) in configured {
        let identifier = peer
            .parse::<EndpointId>()
            .map_err(|error| format!("p2p.peerDetails: \"{peer}\" is not a node id: {error}"))?;
        let checked = PeerDetails::checked(given.name.as_deref(), given.web_address.as_deref())
            .map_err(|error| format!("p2p.peerDetails: peer {identifier}: {error}"))?;
        if details.insert(identifier, checked).is_some() {
            return Err(format!(
                "p2p.peerDetails: peer {identifier} is listed twice (two spellings of one node id); list it once"
            ));
        }
    }
    Ok(details)
}

/// `settings` (a company's `ledger.json`) with `details` for `peer`, replacing
/// what it had under any spelling of its id. Empty details take the entry out,
/// and the last entry takes `peerDetails` with it, so a release that does not
/// know the key reads the file again. Everything else is kept, in its order.
pub(crate) fn with_details(
    settings: &str,
    peer: EndpointId,
    details: &PeerDetails,
) -> Result<String, Refusal> {
    let invalid = |message: String| refused("INVALID_INPUT", message);
    let mut value: Value = serde_json::from_str(settings)
        .map_err(|error| invalid(format!("the ledger's ledger.json does not parse: {error}")))?;
    let peer_to_peer = value
        .get_mut("p2p")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| invalid("the ledger has no p2p settings: it has no peers".to_owned()))?;
    let entries = peer_to_peer
        .entry("peerDetails")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid("p2p.peerDetails is not an object".to_owned()))?;
    entries.retain(|key, _| key.parse::<EndpointId>().ok() != Some(peer));
    if !details.is_empty() {
        entries.insert(peer.to_string(), json!(details));
    }
    if entries.is_empty() {
        peer_to_peer.shift_remove("peerDetails");
    }
    Ok(serde_json::to_string_pretty(&value).expect("JSON") + "\n")
}

/// When each peer was last heard from: a sync message read from it (its
/// answer to our exchange, or anything on a connection it opened). Clones share one map; only allowlisted
/// peers reach it, so it is bounded by the allowlist.
#[derive(Debug, Clone, Default)]
pub struct HeardFrom(Arc<Mutex<HashMap<EndpointId, Heard>>>);

/// One peer's last message: the time to show, and the one to measure by,
/// which a change of the machine's clock does not move.
#[derive(Debug, Clone, Copy)]
struct Heard {
    shown: chrono::DateTime<chrono::Utc>,
    measured: Instant,
}

impl HeardFrom {
    pub fn record(&self, peer: EndpointId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                peer,
                Heard {
                    shown: chrono::Utc::now(),
                    measured: Instant::now(),
                },
            );
    }

    #[cfg(test)]
    pub fn has_heard(&self, peer: EndpointId) -> bool {
        self.last(peer).is_some()
    }

    fn last(&self, peer: EndpointId) -> Option<Heard> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&peer)
            .copied()
    }
}

/// A server this company syncs with (011 unit 15), connected or not.
#[derive(SimpleObject, Debug, Clone, PartialEq, Eq)]
pub struct MeshPeer {
    /// Its node id for this company.
    #[graphql(name = "id")]
    pub identifier: String,
    /// What this server's operator calls it; null until named
    /// (`setPeerDetails` on the node endpoint).
    pub name: Option<String>,
    /// Where its API is served, `https://host[:port]` (`http` only for
    /// localhost), as this server's operator set it; null until set.
    pub web_address: Option<String>,
    /// Where this server reaches it (`p2p.peerAddresses`), for an admin's key
    /// or the operator's; empty for every other key, and for a peer found
    /// through a relay alone.
    pub addresses: Vec<String>,
    /// Connected now, or heard from within the last three sync intervals (15
    /// seconds unless the node's settings say otherwise).
    pub connected: bool,
    /// When it last answered a sync round, or sent a message on a connection
    /// it opened (RFC 3339, UTC); null when it has done neither since this
    /// company last started here.
    pub last_heard_from: Option<String>,
}

/// A company's peers, as [`MeshPeer`]s are read from. Clones share the
/// details, so a name set on the node endpoint shows at once.
#[derive(Debug, Clone)]
pub struct MeshPeers {
    /// Each listed peer with its configured addresses, in the settings' order.
    listed: Arc<Vec<(EndpointId, Vec<String>)>>,
    details: Arc<RwLock<BTreeMap<EndpointId, PeerDetails>>>,
    heard: HeardFrom,
    neighbours: p2p::node::PeerRegistry,
    connected_window: Duration,
}

impl MeshPeers {
    /// The peers `configuration` lists, `own` (this server's id, which a
    /// shared list may hold) left out.
    pub fn new(
        configuration: &PeerToPeerConfiguration,
        own: &str,
        heard: HeardFrom,
        neighbours: p2p::node::PeerRegistry,
    ) -> Result<Self, String> {
        let mut addresses: HashMap<EndpointId, Vec<String>> = configuration
            .peer_addresses
            .iter()
            .filter_map(|(peer, addresses)| Some((peer.parse().ok()?, addresses.clone())))
            .collect();
        let mut listed: Vec<(EndpointId, Vec<String>)> = Vec::new();
        for peer in &configuration.bootstrap_endpoint_identifiers {
            let identifier: EndpointId = peer
                .parse()
                .map_err(|error| format!("\"{peer}\" is not a node id: {error}"))?;
            if identifier.to_string() != own && listed.iter().all(|(known, _)| *known != identifier)
            {
                listed.push((
                    identifier,
                    addresses.remove(&identifier).unwrap_or_default(),
                ));
            }
        }
        let details = parse_details(&configuration.peer_details)?;
        for stranger in details
            .keys()
            .filter(|peer| listed.iter().all(|(known, _)| known != *peer))
        {
            tracing::warn!(
                peer = %stranger,
                "p2p.peerDetails names a server that is not one of this company's peers (p2p.bootstrapEndpointIds); it is not shown"
            );
        }
        Ok(MeshPeers {
            listed: Arc::new(listed),
            details: Arc::new(RwLock::new(details)),
            heard,
            neighbours,
            connected_window: Duration::from_millis(
                configuration.anti_entropy_interval_milliseconds,
            )
            .saturating_mul(CONNECTED_INTERVALS),
        })
    }

    /// Show `details` for `peer` from now on.
    pub fn set_details(&self, peer: EndpointId, details: PeerDetails) {
        self.details
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(peer, details);
    }

    /// Every peer as it is now, with its addresses only when `with_addresses`.
    pub fn list(&self, with_addresses: bool) -> Vec<MeshPeer> {
        let neighbours: std::collections::HashSet<String> = self
            .neighbours
            .list()
            .into_iter()
            .map(|peer| peer.identifier)
            .collect();
        let details = self.details.read().unwrap_or_else(PoisonError::into_inner);
        self.listed
            .iter()
            .map(|(peer, addresses)| {
                let identifier = peer.to_string();
                let heard = self.heard.last(*peer);
                let known = details.get(peer).cloned().unwrap_or_default();
                MeshPeer {
                    name: known.name,
                    web_address: known.web_address,
                    addresses: if with_addresses {
                        addresses.clone()
                    } else {
                        Vec::new()
                    },
                    connected: neighbours.contains(&identifier)
                        || heard
                            .is_some_and(|heard| heard.measured.elapsed() < self.connected_window),
                    last_heard_from: heard.map(|heard| {
                        heard
                            .shown
                            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                    }),
                    identifier,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> EndpointId {
        iroh::SecretKey::generate().public()
    }

    /// `peer` in base32, the other spelling a node id is read in.
    fn base32(peer: EndpointId) -> String {
        let bits: String = peer
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:08b}"))
            .collect();
        bits.as_bytes()
            .chunks(5)
            .map(|chunk| {
                let digits = format!("{:0<5}", String::from_utf8_lossy(chunk));
                let value = usize::from_str_radix(&digits, 2).expect("bits");
                char::from(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[value])
            })
            .collect()
    }

    fn named(name: &str) -> PeerDetails {
        PeerDetails::checked(Some(name), None).expect("a name")
    }

    /// A web address is an origin a UI can link to: `https`, or `http` on
    /// this machine alone, kept in one spelling. A script, a plain-`http`
    /// server, user info or a path is refused, and the refusal repeats none
    /// of it. A name follows the rule of a person's name.
    ///
    /// Bug-catch: allow every scheme and `javascript:` becomes a link in the
    /// UI; allow `http` anywhere and a key typed there crosses the network in
    /// the clear; keep the text as typed and a password in it is shown to
    /// every key; keep a host that no longer reads as itself and the
    /// company's settings do not load at its next start.
    #[test]
    fn a_peers_web_address_is_an_origin_and_its_name_a_name() {
        let web =
            |text: &str| PeerDetails::checked(None, Some(text)).map(|details| details.web_address);
        for (given, kept) in [
            ("https://ledger.acme.com", "https://ledger.acme.com"),
            (" https://Ledger.ACME.com/ ", "https://ledger.acme.com"),
            ("https://ledger.acme.com.", "https://ledger.acme.com"),
            (
                "https://ledger.acme.com:8443",
                "https://ledger.acme.com:8443",
            ),
            ("http://localhost:3000", "http://localhost:3000"),
            ("http://127.0.0.1:3000", "http://127.0.0.1:3000"),
            ("http://[::1]:3000", "http://[::1]:3000"),
        ] {
            assert_eq!(web(given), Ok(Some(kept.to_owned())), "{given}");
        }
        for refused in [
            "javascript:alert(1)",
            "http://ledger.acme.com",
            "http://localhost.acme.com",
            "ftp://ledger.acme.com",
            "https://boss:hunter2@ledger.acme.com",
            "https://ledger.acme.com/hunter2",
            "https://ledger.acme.com/?key=hunter2",
            "https://ledger.acme.com/#hunter2",
            "ledger.acme.com",
            "https://foo.09..",
            "https://0x7f.1..",
            &format!("https://{}.com", "a".repeat(250)),
        ] {
            let error = web(refused).expect_err(refused);
            assert!(!error.contains("hunter2"), "{error}");
        }
        assert_eq!(web("  "), Ok(None), "an empty one is none");
        assert_eq!(
            named(" Miami office ").name.as_deref(),
            Some("Miami office")
        );
        assert!(PeerDetails::checked(Some("Miami\u{202E}eciffo"), None).is_err());
        assert!(PeerDetails::checked(Some(&"x".repeat(101)), None).is_err());
    }

    /// Details go into `ledger.json` beside everything else, which is kept in
    /// its order; a peer written under another spelling of its id is
    /// replaced; and clearing the last entry gives back the file 0.9.0 reads.
    ///
    /// Bug-catch: match keys as text and a peer whose id was typed in base32
    /// is listed twice, so the company's settings no longer load; leave an
    /// empty `peerDetails` behind and 0.9.0 refuses the file.
    #[test]
    fn details_are_written_beside_the_other_settings_and_leave_no_trace() {
        let (first, second) = (peer(), peer());
        let before = "{\n  \"signing\": {\n    \"enabled\": true\n  },\n  \"p2p\": {\n    \"swarmTopic\": \"t\",\n    \"enabled\": true,\n    \"meshId\": \"m\"\n  }\n}\n";
        let one = with_details(before, first, &named("Miami")).expect("one");
        let respelled = one.replace(&first.to_string(), &base32(first));
        assert_eq!(base32(first).parse::<EndpointId>().ok(), Some(first));
        let renamed = with_details(&respelled, first, &named("Tampa")).expect("renamed");
        let value: Value = serde_json::from_str(&renamed).expect("JSON");
        assert_eq!(
            value["p2p"]["peerDetails"],
            json!({ first.to_string(): { "name": "Tampa" } })
        );
        let two = with_details(&renamed, second, &named("Miami")).expect("two");
        let one_left = with_details(&two, first, &PeerDetails::default()).expect("one left");
        assert!(one_left.contains(&second.to_string()), "{one_left}");
        assert_eq!(
            with_details(&one_left, second, &PeerDetails::default()).expect("none left"),
            before
        );
        assert!(with_details("{}", first, &named("Miami")).is_err());
    }

    /// Every listed peer is shown, once and in the settings' order, connected
    /// or not; this server is not; details for a server no longer listed are
    /// passed over. A peer is connected as a gossip neighbour, or while it was
    /// heard from within three intervals, and what was heard stays after.
    ///
    /// Bug-catch: list the neighbours and a server that went down vanishes;
    /// judge `connected` by the neighbours alone and a healthy peer of a large
    /// mesh shows as down; by the time heard alone and it never shows as down.
    #[test]
    fn every_listed_peer_is_shown_connected_or_not() {
        let (own, quiet, neighbour, heard_peer) = (peer(), peer(), peer(), peer());
        let configuration = PeerToPeerConfiguration {
            bootstrap_endpoint_identifiers: [quiet, own, neighbour, heard_peer, quiet]
                .iter()
                .map(ToString::to_string)
                .collect(),
            peer_addresses: BTreeMap::from([(
                quiet.to_string(),
                vec!["quiet.example:4433".to_owned()],
            )]),
            peer_details: BTreeMap::from([
                (quiet.to_string(), named("Quiet")),
                (peer().to_string(), named("Gone")),
            ]),
            ..PeerToPeerConfiguration::default()
        };
        let heard = HeardFrom::default();
        let registry = p2p::node::PeerRegistry::new();
        registry.upsert(neighbour.to_string());
        let peers = MeshPeers::new(&configuration, &own.to_string(), heard.clone(), registry)
            .expect("peers");
        heard.record(heard_peer);
        let shown = peers.list(true);
        assert_eq!(
            shown
                .iter()
                .map(|peer| (peer.identifier.clone(), peer.connected))
                .collect::<Vec<_>>(),
            vec![
                (quiet.to_string(), false),
                (neighbour.to_string(), true),
                (heard_peer.to_string(), true),
            ]
        );
        assert_eq!(shown[0].name.as_deref(), Some("Quiet"));
        assert_eq!(shown[0].addresses, vec!["quiet.example:4433"]);
        assert_eq!(shown[0].last_heard_from, None);
        assert!(shown[2].last_heard_from.is_some());
        assert!(peers.list(false)[0].addresses.is_empty());

        // Three of the default five-second intervals, and more.
        heard
            .0
            .lock()
            .expect("heard")
            .get_mut(&heard_peer)
            .expect("recorded")
            .measured = Instant::now()
            .checked_sub(Duration::from_secs(16))
            .expect("up for 16 seconds");
        let later = peers.list(true);
        assert!(!later[2].connected, "silent for three intervals");
        assert_eq!(later[2].last_heard_from, shown[2].last_heard_from);
        assert!(later[1].connected, "still a neighbour");
    }
}
