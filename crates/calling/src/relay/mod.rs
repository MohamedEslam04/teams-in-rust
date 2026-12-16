//! TURN credentials from `trap/tokens`, and the relay they are good for.
//!
//! `GET https://teams.microsoft.com/trap/tokens` with `api-version: 2`, `X-MS-Migration: True` and
//! the IC3 bearer answers `{tokens:[{realm, username, password}], expires}` (rusty-teams
//! `crates/calling/src/relay.rs`, MIT; teams-lite `NATIVE-CALLING.md` §2.6). The TURN hosts are
//! not in the answer: the web client reads them from a `relayConfig` (`Relay.Turn.fqdns`, ports)
//! that IronTeams has not found yet, and rusty-teams uses `gateway-<geo>.az.relay.teams.cloud.microsoft`
//! on udp 3478 and tcp/tls 443. Those gateways answer Allocate with `300 Try Alternate`, which
//! webrtc-rs does not follow, so [`resolve_ice_servers`] follows it first ([`allocate`]) and names
//! the relay that allocates by its address. Where UDP is blocked, [`resolve_tls_ice_servers`] finds
//! the relay over TLS on port 443 and points webrtc-rs at a loopback shim to it ([`tls`]).
//!
//! The call paths use [`resolve`]: it races the UDP probe against the TLS one (TLS joins
//! [`TLS_HEAD_START`] later, so UDP wins wherever it works), gives up after [`RESOLVE_BUDGET`],
//! and keeps what it found per region ([`RelayCache`]), so a call does not probe again. Before
//! it, every call probed over UDP only: where UDP is blocked that took 10-21 s and found nothing,
//! so the call had no relay at all (calls audit 2026-12-16, edge #1).

pub mod allocate;
pub mod tls;

use crate::error::{Error, Result};
use crate::types::IceServer;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use teams_proto::Client;
use teams_proto::broker::Audience;
use tokio_rustls::rustls;

pub const TOKENS_URL: &str = "https://teams.microsoft.com/trap/tokens";
/// The relay rusty-teams defaults to (EU geo). Other geos are expected at
/// `gateway-<geo>.az.relay.teams.cloud.microsoft`.
pub const DEFAULT_RELAY_HOST: &str = "gateway-eu.az.relay.teams.cloud.microsoft";
/// The relay gateways' TURN port over UDP.
pub const RELAY_UDP_PORT: u16 = 3478;
/// How long the UDP probe has the race to itself before the TLS one joins ([`race`]). A UDP
/// probe that works answers in a few round trips; this keeps TLS (TCP, worse for media) for the
/// networks where it does not.
pub const TLS_HEAD_START: Duration = Duration::from_millis(1500);
/// The longest [`resolve`] looks for a relay (DNS and both probes). A silent UDP probe alone took
/// 10-21 s, which an answer must not wait.
pub const RESOLVE_BUDGET: Duration = Duration::from_secs(8);
/// A cached relay is dropped this long before its grant expires, so a call never starts on
/// credentials about to lapse.
const EXPIRY_MARGIN: Duration = Duration::from_secs(300);
/// The longest a relay found is used again. A grant lasts a week (604800 s), but the relay a
/// gateway redirects to is one relay instance, which can be drained long before that.
const FOUND_FOR: Duration = Duration::from_secs(3600);

/// One set of TURN long-term credentials.
#[derive(Clone, Deserialize)]
pub struct RelayCredentials {
    #[serde(default)]
    pub realm: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for RelayCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the credentials.
        f.debug_struct("RelayCredentials")
            .field("realm", &self.realm)
            .finish_non_exhaustive()
    }
}

/// The `trap/tokens` answer.
#[derive(Debug, Clone)]
pub struct RelayGrant {
    pub credentials: Vec<RelayCredentials>,
    /// How long the credentials stay valid (`expires`, seconds; zero when not given).
    pub expires_in: Duration,
}

#[derive(Deserialize)]
struct TokensAnswer {
    tokens: Vec<RelayCredentials>,
    #[serde(default)]
    expires: u64,
}

/// Parses a `trap/tokens` answer. Fails when it holds no credentials.
pub fn parse_tokens(body: &str) -> Result<RelayGrant> {
    let a: TokensAnswer = serde_json::from_str(body)?;
    if a.tokens.is_empty() {
        return Err(Error::Protocol(
            "trap/tokens returned no relay token".into(),
        ));
    }
    Ok(RelayGrant {
        credentials: a.tokens,
        expires_in: Duration::from_secs(a.expires),
    })
}

/// One ICE server per credential set, each listing UDP, TCP and TLS on `relay_host`.
pub fn ice_servers(grant: &RelayGrant, relay_host: &str) -> Vec<IceServer> {
    grant
        .credentials
        .iter()
        .map(|c| IceServer {
            urls: vec![
                format!("turn:{relay_host}:3478?transport=udp"),
                format!("turn:{relay_host}:443?transport=tcp"),
                format!("turns:{relay_host}:443"),
            ],
            username: Some(c.username.clone()),
            credential: Some(c.password.clone()),
        })
        .collect()
}

/// Request headers: one credential (the IC3 bearer), `api-version: 2`, `X-MS-Migration`.
pub fn relay_headers(ic3_token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {ic3_token}")),
        ("api-version", "2".into()),
        ("X-MS-Migration", "True".into()),
        ("Accept", "application/json".into()),
        ("User-Agent", teams_proto::client_info::USER_AGENT.into()),
    ]
}

/// Fetches TURN credentials. The IC3 token is sent by hand: `Client::request_as` would refuse
/// `teams.microsoft.com` for the IC3 audience. Without them a call has host candidates only, so
/// the read goes once more on a dropped connection (it is a GET), and once more with fresh tokens
/// on a 401, as `teams_proto::Client::request` does for every other service.
pub async fn fetch_grant(client: &Client) -> Result<RelayGrant> {
    let mut resent = false;
    let mut refreshed = false;
    let mut attempt = 0;
    let (resp, rq) = loop {
        attempt += 1;
        let ic3 = client.token_for(&Audience::Ic3).await?;
        let mut req = client.http().get(TOKENS_URL);
        for (k, v) in relay_headers(&ic3) {
            req = req.header(k, v);
        }
        let mut rq =
            teams_proto::reqlog::Req::begin_str(&reqwest::Method::GET, TOKENS_URL, attempt);
        let resp = match rq.send(req).await {
            Ok(resp) => resp,
            Err(e) if !resent && (e.is_connect() || e.is_request()) && !e.is_timeout() => {
                resent = true;
                tracing::info!(err = %e, "trap/tokens: connection lost, asking again");
                continue;
            }
            Err(e) => return Err(teams_proto::Error::from(e).into()),
        };
        if resp.status().as_u16() == 401 && !refreshed {
            refreshed = true;
            tracing::warn!("trap/tokens: 401, tokens refreshed and asked again");
            client.refresh_all().await?;
            continue;
        }
        break (resp, rq);
    };
    let status = resp.status().as_u16();
    let body = rq.text(resp).await.map_err(teams_proto::Error::from)?;
    if !(200..300).contains(&status) {
        return Err(Error::Status {
            op: "trap_tokens",
            status,
            body: body.chars().take(400).collect(),
        });
    }
    parse_tokens(&body)
}

/// Fetches TURN credentials and turns them into ICE servers on `relay_host`.
pub async fn fetch_ice_servers(
    client: &Client,
    relay_host: &str,
) -> Result<(Vec<IceServer>, Duration)> {
    let grant = fetch_grant(client).await?;
    Ok((ice_servers(&grant, relay_host), grant.expires_in))
}

fn gateway(geo: &str) -> String {
    format!("gateway-{geo}.az.relay.teams.cloud.microsoft")
}

/// The relay gateways to try for an authz `region`, best first: the region's geos when known,
/// then the `world` gateway, then [`DEFAULT_RELAY_HOST`]. The geos are the gateway names that
/// resolve in DNS (`eu`, `us`, `in`, `world`; no `apac`, `ap`, `asia`, `au` or `jp`, checked
/// 2026-12-16). There is no Asia-Pacific gateway by name, but `world` is a Traffic Manager name
/// that resolves to the relays nearest the asker (Japan West, Australia Southeast, Southeast
/// Asia, Central India seen 2026-12-16), so an Asia-Pacific region starts there, then tries the
/// Indian gateway before the European default. The rest of the map is a guess, which is why every
/// list ends in the gateways that serve anyone.
pub fn relay_hosts(region: &str) -> Vec<String> {
    let geos: &[&str] = match region.to_ascii_lowercase().as_str() {
        "amer" | "noam" | "us" | "ca" | "latam" | "br" => &["us"],
        "emea" | "eu" | "europe" | "uk" | "fr" | "de" | "ch" | "no" | "se" => &["eu"],
        "in" => &["in"],
        "apac" | "ap" | "asia" | "au" | "jp" | "kr" | "sg" | "hk" => &["world", "in"],
        _ => &[],
    };
    let mut hosts: Vec<String> = geos.iter().copied().map(gateway).collect();
    for fallback in [gateway("world"), DEFAULT_RELAY_HOST.to_owned()] {
        if !hosts.contains(&fallback) {
            hosts.push(fallback);
        }
    }
    hosts
}

/// One ICE server per credential set naming the relay at `relay` (an address [`allocate::find_relay`]
/// returned) over UDP, the only TURN transport webrtc-rs 0.21.1 speaks.
pub fn resolved_ice_servers(grant: &RelayGrant, relay: SocketAddr) -> Vec<IceServer> {
    grant
        .credentials
        .iter()
        .map(|c| IceServer {
            urls: vec![format!("turn:{relay}?transport=udp")],
            username: Some(c.username.clone()),
            credential: Some(c.password.clone()),
        })
        .collect()
}

/// [`resolved_ice_servers`] plus a STUN server on the same relay, for a relay reached over UDP.
///
/// webrtc-rs gathers server reflexive candidates only from `stun:` URLs, never from a TURN
/// allocation, so without one our SDP had no public address at all: host and relay only. A native
/// caller with no UDP server reflexive candidate of his own (UDP only through his relay) then had
/// no path to us: his relay only lets in the addresses we advertised, and ours refused his
/// (`CreatePermission` 403), so ICE never left Checking and the service ended the call 12 s in
/// (410/3808 `MediaError`, live 2026-12-15). A native client advertises the server reflexive
/// address the same relays report. The relays answer an unauthenticated Binding with
/// XOR-MAPPED-ADDRESS (probed 2026-12-15); the relay's address is named, not a gateway's name,
/// because webrtc-rs takes a Binding answer only from the address it asked. Not over the TLS shim:
/// a Binding through it would report the TLS connection's mapping, not a UDP one.
pub fn udp_ice_servers(grant: &RelayGrant, relay: SocketAddr) -> Vec<IceServer> {
    let mut servers = resolved_ice_servers(grant, relay);
    servers.push(IceServer {
        urls: vec![format!("stun:{relay}")],
        username: None,
        credential: None,
    });
    servers
}

/// The first address of each family `host` resolves to on `port`, IPv4 first.
async fn host_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| Error::Protocol(format!("resolve {host}: {e}")))?
        .collect();
    Ok(ipv4_first(addrs))
}

/// The first address of each family, IPv4 first. Media binds IPv6 too now, but the relays are
/// tried over IPv4 first, as before: IPv6 is the way out only where IPv4 has none.
pub fn ipv4_first(mut addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addrs.sort_by_key(|a| a.is_ipv6());
    addrs.dedup_by_key(|a| a.is_ipv6());
    addrs
}

/// The relay `host` leads to: its first address of each family is probed (IPv4 first).
async fn probe_host(host: &str, credentials: &RelayCredentials) -> Result<SocketAddr> {
    let mut last = Error::Protocol(format!("{host} has no address"));
    for addr in host_addrs(host, RELAY_UDP_PORT).await? {
        match allocate::find_relay(addr, credentials).await {
            Ok(relay) => return Ok(relay),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// [`probe_host`] over TLS to port 443, the certificate checked for `host`.
async fn probe_host_tls(
    host: &str,
    credentials: &RelayCredentials,
    config: &Arc<rustls::ClientConfig>,
) -> Result<tls::TlsRelay> {
    let mut last = Error::Protocol(format!("{host} has no address"));
    for addr in host_addrs(host, tls::RELAY_TLS_PORT).await? {
        match tls::find_relay_tls(addr, host, credentials, Arc::clone(config)).await {
            Ok(relay) => return Ok(relay),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Fetches TURN credentials and finds the relay that allocates with them, starting from
/// `relay_host` when given, else from [`relay_hosts`] for the authz `region`. The relay found
/// also serves STUN ([`udp_ice_servers`]). When no gateway leads to a relay, the ICE servers name
/// the first gateway as before (webrtc-rs will log the `300 Try Alternate`), without STUN (a
/// name resolves to whichever gateway DNS picks, and webrtc-rs takes a Binding answer only from
/// the address it asked), so a call still connects wherever host candidates do.
pub async fn resolve_ice_servers(
    client: &Client,
    region: &str,
    relay_host: Option<&str>,
) -> Result<(Vec<IceServer>, Duration)> {
    let grant = fetch_grant(client).await?;
    let hosts = match relay_host {
        Some(h) => vec![h.to_owned()],
        None => relay_hosts(region),
    };
    let credentials = grant
        .credentials
        .first()
        .ok_or_else(|| Error::Protocol("relay grant holds no credentials".into()))?;
    for host in &hosts {
        match probe_host(host, credentials).await {
            Ok(relay) => {
                tracing::info!(%host, %relay, "TURN relay found");
                return Ok((udp_ice_servers(&grant, relay), grant.expires_in));
            }
            Err(e) => tracing::warn!(%host, "no TURN relay: {e}"),
        }
    }
    Ok((ice_servers(&grant, &hosts[0]), grant.expires_in))
}

/// [`resolve_ice_servers`] for a network that blocks UDP: finds the relay over TLS on port 443
/// and starts a [`tls::TlsShim`] to it, which the ICE servers name. The shim must be kept for as
/// long as any peer connection built from them. Fails when no gateway takes a TLS allocation.
pub async fn resolve_tls_ice_servers(
    client: &Client,
    region: &str,
    relay_host: Option<&str>,
) -> Result<(Vec<IceServer>, Duration, tls::TlsShim)> {
    let grant = fetch_grant(client).await?;
    let hosts = match relay_host {
        Some(h) => vec![h.to_owned()],
        None => relay_hosts(region),
    };
    let credentials = grant
        .credentials
        .first()
        .ok_or_else(|| Error::Protocol("relay grant holds no credentials".into()))?;
    let config = tls::client_config();
    let mut last = Error::Protocol("no TURN relay over TLS".into());
    for host in &hosts {
        match probe_host_tls(host, credentials, &config).await {
            Ok(relay) => {
                tracing::info!(%host, relay = %relay.addr, "TURN relay over TLS found");
                let shim = tls::TlsShim::start(relay, config).await?;
                let ice = resolved_ice_servers(&grant, shim.local_addr());
                return Ok((ice, grant.expires_in, shim));
            }
            Err(e) => {
                tracing::warn!(%host, "no TURN relay over TLS: {e}");
                last = e;
            }
        }
    }
    Err(last)
}

/// How a call's media reaches its relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    /// TURN over UDP to the relay (and STUN on it).
    Udp,
    /// TURN over TLS on port 443, through a loopback [`tls::TlsShim`].
    Tls,
    /// No relay found: the ICE servers name a gateway webrtc-rs cannot use, or there are none.
    #[default]
    None,
}

/// The relay a probe found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The relay's address on UDP 3478.
    Udp(SocketAddr),
    /// The relay reached over TLS on 443.
    Tls(tls::TlsRelay),
}

impl Found {
    fn addr(&self) -> SocketAddr {
        match self {
            Self::Udp(a) => *a,
            Self::Tls(r) => r.addr,
        }
    }
}

/// A relay gateway: its name (what its TLS certificate names, also the SNI) and the addresses
/// it resolved to, IPv4 first ([`ipv4_first`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    pub name: String,
    /// Where to probe over UDP (port 3478).
    pub udp: Vec<SocketAddr>,
    /// Where to probe over TLS (port 443).
    pub tls: Vec<SocketAddr>,
}

/// The relay a call's media uses: its ICE servers and, over TLS, the shim they name. Give it to
/// [`crate::media::MediaSession::with_relay`], which keeps the shim for the life of the session;
/// one `Relay` serves one session (the shim's streams are that session's allocations).
#[derive(Default)]
pub struct Relay {
    pub ice: Vec<IceServer>,
    pub transport: Transport,
    /// How long the credentials stay valid.
    pub expires_in: Duration,
    shim: Option<tls::TlsShim>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The ICE servers carry the credentials.
        f.debug_struct("Relay")
            .field("transport", &self.transport)
            .field("ice_servers", &self.ice.len())
            .field("shim", &self.shim.as_ref().map(tls::TlsShim::local_addr))
            .finish()
    }
}

impl Relay {
    /// No relay: host and server reflexive candidates only.
    pub fn none() -> Self {
        Self::default()
    }

    /// The ICE servers for `found`, starting the TLS shim when it was found over TLS.
    pub async fn from_found(
        grant: &RelayGrant,
        found: &Found,
        config: Arc<rustls::ClientConfig>,
    ) -> Result<Self> {
        Ok(match found {
            Found::Udp(relay) => Self {
                ice: udp_ice_servers(grant, *relay),
                transport: Transport::Udp,
                expires_in: grant.expires_in,
                shim: None,
            },
            Found::Tls(relay) => {
                let shim = tls::TlsShim::start(relay.clone(), config).await?;
                Self {
                    ice: resolved_ice_servers(grant, shim.local_addr()),
                    transport: Transport::Tls,
                    expires_in: grant.expires_in,
                    shim: Some(shim),
                }
            }
        })
    }

    /// The ICE servers naming `host` as it is, for when no relay was found (webrtc-rs logs the
    /// gateway's `300 Try Alternate`); a call still connects wherever host candidates do.
    fn unresolved(grant: &RelayGrant, host: &str) -> Self {
        Self {
            ice: ice_servers(grant, host),
            transport: Transport::None,
            expires_in: grant.expires_in,
            shim: None,
        }
    }

    /// The ICE servers, and the shim they name (keep it as long as any peer built from them).
    pub fn into_parts(self) -> (Vec<IceServer>, Option<tls::TlsShim>) {
        (self.ice, self.shim)
    }
}

/// Probes `gateways` in order over UDP and, [`TLS_HEAD_START`]-like `head_start` later (at once
/// when the UDP probe has failed everywhere), over TLS; the first relay found wins, the other
/// probe is dropped. Fails when both fail. Bounded by the probes' own timeouts; [`resolve`]
/// bounds it further with [`RESOLVE_BUDGET`].
pub async fn race(
    gateways: &[Gateway],
    credentials: &RelayCredentials,
    config: Arc<rustls::ClientConfig>,
    head_start: Duration,
) -> Result<Found> {
    let udp = async {
        let mut last = Error::Protocol("no gateway address to probe over UDP".into());
        for g in gateways {
            for &addr in &g.udp {
                match allocate::find_relay(addr, credentials).await {
                    Ok(relay) => {
                        tracing::info!(gateway = %g.name, %relay, "TURN relay found over UDP");
                        return Ok(Found::Udp(relay));
                    }
                    Err(e) => {
                        tracing::warn!(gateway = %g.name, %addr, "no TURN relay over UDP: {e}");
                        last = e;
                    }
                }
            }
        }
        Err(last)
    };
    let tls = async {
        let mut last = Error::Protocol("no gateway address to probe over TLS".into());
        for g in gateways {
            for &addr in &g.tls {
                match tls::find_relay_tls(addr, &g.name, credentials, Arc::clone(&config)).await {
                    Ok(relay) => {
                        tracing::info!(gateway = %g.name, relay = %relay.addr, "TURN relay found over TLS");
                        return Ok(Found::Tls(relay));
                    }
                    Err(e) => {
                        tracing::warn!(gateway = %g.name, %addr, "no TURN relay over TLS: {e}");
                        last = e;
                    }
                }
            }
        }
        Err(last)
    };
    tokio::pin!(udp, tls);
    let head = tokio::time::sleep(head_start);
    tokio::pin!(head);
    let mut tls_go = false;
    let mut udp_failed: Option<Error> = None;
    let mut tls_failed: Option<Error> = None;
    let both = |u: &Error, t: &Error| Error::Protocol(format!("no TURN relay: UDP {u}; TLS {t}"));
    loop {
        tokio::select! {
            r = &mut udp, if udp_failed.is_none() => match r {
                Ok(found) => return Ok(found),
                Err(e) => {
                    if let Some(t) = &tls_failed {
                        return Err(both(&e, t));
                    }
                    udp_failed = Some(e);
                    tls_go = true;
                }
            },
            () = &mut head, if !tls_go => tls_go = true,
            r = &mut tls, if tls_go && tls_failed.is_none() => match r {
                Ok(found) => return Ok(found),
                Err(e) => {
                    if let Some(u) = &udp_failed {
                        return Err(both(u, &e));
                    }
                    tls_failed = Some(e);
                }
            },
        }
    }
}

/// The relays found, per region, with the grant they were found with.
///
/// An entry lasts until its grant expires (less [`EXPIRY_MARGIN`]) and at most [`FOUND_FOR`],
/// and only on the network it was found on: the local address the system routes to the relay
/// from must be the same, so moving from the office (UDP blocked) to home finds the relay again.
#[derive(Debug, Default)]
pub struct RelayCache {
    entries: Mutex<HashMap<String, Cached>>,
}

#[derive(Debug, Clone)]
struct Cached {
    grant: RelayGrant,
    found: Found,
    until: Instant,
    route: Option<IpAddr>,
}

impl RelayCache {
    /// What `key` found, unless it expired at `now` or `route` now gives another local address.
    pub fn get(
        &self,
        key: &str,
        now: Instant,
        route: impl Fn(SocketAddr) -> Option<IpAddr>,
    ) -> Option<(RelayGrant, Found)> {
        let mut entries = lock(&self.entries);
        let fresh = entries
            .get(key)
            .is_some_and(|c| now < c.until && route(c.found.addr()) == c.route);
        if !fresh {
            entries.remove(key);
            return None;
        }
        entries.get(key).map(|c| (c.grant.clone(), c.found.clone()))
    }

    /// Keeps what `key` found at `now`, unless its grant is too short-lived to keep.
    pub fn put(
        &self,
        key: &str,
        grant: &RelayGrant,
        found: &Found,
        now: Instant,
        route: impl Fn(SocketAddr) -> Option<IpAddr>,
    ) {
        let Some(left) = grant.expires_in.checked_sub(EXPIRY_MARGIN) else {
            return;
        };
        if left.is_zero() {
            return;
        }
        let cached = Cached {
            grant: grant.clone(),
            found: found.clone(),
            until: now + left.min(FOUND_FOR),
            route: route(found.addr()),
        };
        lock(&self.entries).insert(key.to_owned(), cached);
    }

    pub fn forget(&self, key: &str) {
        lock(&self.entries).remove(key);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

static CACHE: LazyLock<RelayCache> = LazyLock::new(RelayCache::default);

/// The local address the system would send to `to` from (a UDP connect sends nothing): what
/// tells one network from another for [`RelayCache`].
fn route_to(to: SocketAddr) -> Option<IpAddr> {
    let any: IpAddr = if to.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let socket = std::net::UdpSocket::bind((any, 0)).ok()?;
    socket.connect(to).ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

/// Each host's addresses, looked up together; a host that does not resolve has none.
async fn lookup_gateways(hosts: &[String]) -> Vec<Gateway> {
    let lookups = hosts.iter().map(|host| async move {
        let addrs = match host_addrs(host, RELAY_UDP_PORT).await {
            Ok(addrs) => addrs,
            Err(e) => {
                tracing::warn!(%host, "{e}");
                Vec::new()
            }
        };
        Gateway {
            name: host.clone(),
            tls: addrs
                .iter()
                .map(|a| SocketAddr::new(a.ip(), tls::RELAY_TLS_PORT))
                .collect(),
            udp: addrs,
        }
    });
    futures_util::future::join_all(lookups).await
}

/// The relay for a call: the one found for this `region` (and `relay_host`) before, while its
/// grant lasts and the network is the same, else a fresh grant and a [`race`] of UDP against
/// TLS over the region's gateways ([`relay_hosts`]), bounded by [`RESOLVE_BUDGET`]. When nothing
/// is found in time the ICE servers name the first gateway as they are (a call still connects
/// wherever host candidates do). Fails only when the grant cannot be fetched.
pub async fn resolve(client: &Client, region: &str, relay_host: Option<&str>) -> Result<Relay> {
    let key = format!(
        "{}|{}",
        region.to_ascii_lowercase(),
        relay_host.unwrap_or_default()
    );
    let config = tls::client_config();
    if let Some((grant, found)) = CACHE.get(&key, Instant::now(), route_to) {
        match Relay::from_found(&grant, &found, Arc::clone(&config)).await {
            Ok(relay) => {
                tracing::info!(transport = ?relay.transport, relay = %found.addr(), "TURN relay from cache");
                return Ok(relay);
            }
            Err(e) => {
                tracing::warn!("cached TURN relay no longer answers, looking again: {e}");
                CACHE.forget(&key);
            }
        }
    }
    let grant = fetch_grant(client).await?;
    let hosts = match relay_host {
        Some(h) => vec![h.to_owned()],
        None => relay_hosts(region),
    };
    let credentials = grant
        .credentials
        .first()
        .ok_or_else(|| Error::Protocol("relay grant holds no credentials".into()))?;
    let started = Instant::now();
    let search = async {
        let gateways = lookup_gateways(&hosts).await;
        race(&gateways, credentials, Arc::clone(&config), TLS_HEAD_START).await
    };
    let found = match tokio::time::timeout(RESOLVE_BUDGET, search).await {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            tracing::warn!("no TURN relay, the call goes without one: {e}");
            return Ok(Relay::unresolved(&grant, &hosts[0]));
        }
        Err(_) => {
            tracing::warn!(budget = ?RESOLVE_BUDGET, "no TURN relay in time, the call goes without one");
            return Ok(Relay::unresolved(&grant, &hosts[0]));
        }
    };
    let relay = match Relay::from_found(&grant, &found, config).await {
        Ok(relay) => relay,
        Err(e) => {
            tracing::warn!("TURN relay over TLS failed as the shim started: {e}");
            return Ok(Relay::unresolved(&grant, &hosts[0]));
        }
    };
    tracing::info!(transport = ?relay.transport, relay = %found.addr(), took_ms = started.elapsed().as_millis() as u64, "TURN relay resolved");
    CACHE.put(&key, &grant, &found, Instant::now(), route_to);
    Ok(relay)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(expires: u64) -> RelayGrant {
        RelayGrant {
            credentials: vec![RelayCredentials {
                realm: "rtcmedia".into(),
                username: "relay-user".into(),
                password: "relay-pass".into(),
            }],
            expires_in: Duration::from_secs(expires),
        }
    }

    fn found() -> Found {
        Found::Udp("198.51.100.7:3478".parse().unwrap())
    }

    fn home(_: SocketAddr) -> Option<IpAddr> {
        Some("192.0.2.10".parse().unwrap())
    }

    fn office(_: SocketAddr) -> Option<IpAddr> {
        Some("192.0.2.99".parse().unwrap())
    }

    #[test]
    fn a_relay_found_is_used_again_on_the_same_network() {
        let cache = RelayCache::default();
        let now = Instant::now();
        cache.put("emea|", &grant(604_800), &found(), now, home);
        let (g, f) = cache
            .get("emea|", now + Duration::from_secs(60), home)
            .unwrap();
        assert_eq!(f, found());
        assert_eq!(g.credentials[0].username, "relay-user");
        // Another region is another entry.
        assert!(cache.get("amer|", now, home).is_none());
    }

    #[test]
    fn a_cached_relay_expires_with_its_grant_and_after_an_hour_at_most() {
        let cache = RelayCache::default();
        let now = Instant::now();
        // A grant of 10 minutes is kept 5 (the margin), not past it.
        cache.put("emea|", &grant(600), &found(), now, home);
        assert!(
            cache
                .get("emea|", now + Duration::from_secs(299), home)
                .is_some()
        );
        assert!(
            cache
                .get("emea|", now + Duration::from_secs(301), home)
                .is_none()
        );
        // A week's grant: the relay is looked for again after an hour.
        cache.put("emea|", &grant(604_800), &found(), now, home);
        assert!(
            cache
                .get("emea|", now + Duration::from_secs(3599), home)
                .is_some()
        );
        assert!(
            cache
                .get("emea|", now + Duration::from_secs(3601), home)
                .is_none()
        );
    }

    #[test]
    fn a_short_or_missing_expiry_is_not_cached() {
        let cache = RelayCache::default();
        let now = Instant::now();
        cache.put("emea|", &grant(0), &found(), now, home);
        assert!(cache.get("emea|", now, home).is_none());
        cache.put("emea|", &grant(300), &found(), now, home);
        assert!(cache.get("emea|", now, home).is_none());
    }

    #[test]
    fn another_network_looks_for_the_relay_again() {
        let cache = RelayCache::default();
        let now = Instant::now();
        cache.put("emea|", &grant(604_800), &found(), now, home);
        assert!(cache.get("emea|", now, office).is_none());
        // And the stale entry is gone, back home too.
        assert!(cache.get("emea|", now, home).is_none());
    }

    #[test]
    fn a_relay_without_one_debugs_without_credentials() {
        let relay = Relay::unresolved(&grant(60), "gateway.example.test");
        assert_eq!(relay.transport, Transport::None);
        assert_eq!(relay.ice.len(), 1);
        assert!(!format!("{relay:?}").contains("relay-pass"));
        assert_eq!(Relay::none().ice.len(), 0);
    }
}
