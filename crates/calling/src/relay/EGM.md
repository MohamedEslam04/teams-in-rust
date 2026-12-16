# relay

## Overview
TURN relay discovery for call media. Fetches short-lived TURN credentials from the Teams `trap/tokens` endpoint, turns them into ICE servers, and probes the relay gateways with a STUN/TURN `Allocate` (over UDP 3478, or over TLS on 443 through a loopback UDP shim) to find a gateway that accepts the credentials before the WebRTC peer in `../media` is built.

## Interface
- `relay/mod.rs`
  - Constants: `TOKENS_URL` (`https://teams.microsoft.com/trap/tokens`), `DEFAULT_RELAY_HOST`, `RELAY_UDP_PORT` (3478). `pub mod allocate; pub mod tls;`.
  - `RelayCredentials {realm, username, password}` (custom `Debug` omits username and password), `RelayGrant {credentials, expires_in}`.
  - `parse_tokens(&str) -> Result<RelayGrant>`, `ice_servers(&RelayGrant, host) -> Vec<IceServer>` (udp:3478, tcp:443 and turns:443 URLs), `resolved_ice_servers(&RelayGrant, SocketAddr)` (one `turn:<addr>?transport=udp` URL, because webrtc-rs 0.21.1 speaks only UDP TURN), `udp_ice_servers(&RelayGrant, SocketAddr)` (`resolved_ice_servers` plus `stun:<addr>` without credentials, so webrtc-rs gathers server reflexive candidates; only a relay found over UDP), `relay_headers` (Authorization, `api-version`, `X-MS-Migration`, `Accept`, `User-Agent`), `relay_hosts(authz region) -> Vec<String>` (the region's `eu`, `us` or `in` geo gateway `gateway-<geo>.az.relay.teams.cloud.microsoft` when known, `world` then `in` for an Asia-Pacific region (`world` is a Traffic Manager name that resolves to the nearest relays), then the `world` gateway, then `DEFAULT_RELAY_HOST`; the rest of the region-to-geo map is a guess).
  - Race and cache: `TLS_HEAD_START` (1.5 s), `RESOLVE_BUDGET` (8 s), `Transport {Udp, Tls, None}`, `Found {Udp(SocketAddr), Tls(TlsRelay)}`, `Gateway {name, udp, tls}`, `Relay {ice, transport, expires_in}` (`none`, `from_found(grant, found, config)`, `into_parts`; owns the TLS shim; Debug hides the credentials), `race(gateways, credentials, config, head_start) -> Found`, `RelayCache` (`get`, `put`, `forget`), `ipv4_first(addrs)`.
  - `resolve(&Client, region, relay_host) -> Relay`: what every call path uses (call_direct answer and dial, the meeting join and a media restart).
  - Async: `fetch_grant(&Client)`, `fetch_ice_servers(&Client, host)`, `resolve_ice_servers(&Client, region: &str, relay_host: Option<&str>)` (probes each host over UDP in order, the hosts being `relay_hosts(region)` unless `relay_host` is `Some`; follows 300 redirects), `resolve_tls_ice_servers(&Client, region: &str, relay_host: Option<&str>) -> (Vec<IceServer>, Duration, tls::TlsShim)` (the same over TLS).
- `relay/allocate.rs`: `AllocateProbe` (I/O-free TURN Allocate state machine: `new`, `start`, `on_answer`), `ProbeStep {Send, Found}`, `MAX_REDIRECTS` (3), `find_relay(SocketAddr, &RelayCredentials) -> Result<SocketAddr>`.
- `relay/tls.rs`: `RELAY_TLS_PORT` (443), `frame_for_stream`, `StreamDeframer` (`push`, `next_frame`), `TlsRelay`, `client_config()`, `find_relay_tls(...)`, `TlsShim` (`start`, `local_addr`, `turn_url`).

## Invariants
- An empty token list is a protocol error; only the first credential set is probed. A non-2xx response from `trap/tokens` becomes `Error::Status` with the body cut to 400 chars [mod.rs:parse_tokens, fetch_grant].
- `fetch_grant` asks once more on a connection that failed or broke before an answer (not on a timeout), and once more after `Client::refresh_all` on a 401 [mod.rs:fetch_grant].
- Allocate requests always carry REQUESTED-TRANSPORT UDP and a FINGERPRINT; authenticated ones add USERNAME, REALM, NONCE and MESSAGE-INTEGRITY. Answers are ignored unless the transaction id matches [allocate.rs:AllocateProbe::request, on_answer].
- The relay `resolve_ice_servers` finds over UDP is also our STUN server (`udp_ice_servers`): webrtc-rs gathers server reflexive candidates only from `stun:` URLs, and without them a native caller with no UDP server reflexive candidate could not reach us (410/3808, live 2026-12-15). The TLS shim and the unresolved-gateway fallback name no STUN server. The relays answer an unauthenticated Binding (probed 2026-12-15); that such a call now connects is UNVERIFIED live [mod.rs:udp_ice_servers, resolve_ice_servers].
- When no gateway allocates, `resolve_ice_servers` does not fail: it returns the plain `ice_servers` naming the first host (udp, tcp and turns URLs), so a call still connects where host candidates do; `resolve_tls_ice_servers` fails instead [mod.rs:resolve_ice_servers, resolve_tls_ice_servers].
- `host_addrs` probes the first address of each IP family, IPv4 first, and `find_relay` binds an IPv6 socket for IPv6 servers [mod.rs:host_addrs, allocate.rs:find_relay].
- At most 2 challenges (401/438) per server; a 300 needs ALTERNATE-SERVER and fails on a loop or after more than `MAX_REDIRECTS` hops [allocate.rs:MAX_CHALLENGES, on_answer].
- The UDP probe sends up to 3 times (RTO 500 ms, doubling) and ignores replies from other addresses [allocate.rs:find_relay].
- TLS verification is never turned off: rustls with the ring provider and webpki roots, no client auth; connect timeout 5 s, answer timeout 5 s [tls.rs:client_config, connect, ANSWER_TIMEOUT].
- Stream framing: STUN is framed by its length (magic cookie checked), ChannelData is padded to 4 bytes; other first-bit patterns are dropped or error [tls.rs:frame_for_stream, StreamDeframer::next_frame].
- The shim serves at most 8 clients, queues 128 datagrams per stream (overflow dropped) and remembers the last 32 request transaction ids to drop retransmissions [tls.rs:MAX_CLIENTS, QUEUE, SEEN_REQUESTS].

- `race` starts the UDP probe at once and the TLS one `head_start` later (at once when UDP has failed everywhere); the first relay found wins and the other probe is dropped; both failing is an error naming both [mod.rs:race].
- `resolve` answers from `RelayCache` while the entry lives: until the grant expires less 5 min, at most 1 h (a relay instance can be drained before a week's grant ends), and only while the system routes to the relay from the same local address; a cached TLS relay whose shim no longer starts is forgotten. Otherwise it fetches a grant, looks up every gateway, and races, all within `RESOLVE_BUDGET`; with nothing found it returns the unresolved `ice_servers` of the first host (`Transport::None`). It fails only when the grant cannot be fetched [mod.rs:resolve, RelayCache].
- One `Relay` per media session: its TLS shim is that session's allocations, so a media restart resolves again (a cache hit) [mod.rs:Relay].
- The TLS connection goes through the system proxy when one is set (`teams_proto::proxy::connect_tcp`, HTTP CONNECT); the relay's address still comes from local DNS [tls.rs:connect].

## Side Effects
- HTTPS GET to `trap/tokens` with a Bearer IC3 token [mod.rs:fetch_grant].
- DNS lookups for gateway hosts; ephemeral UDP socket for probes; TCP+TLS connections to port 443, through the system proxy when one is set [mod.rs:host_addrs, probe_host, probe_host_tls, race, tls.rs:connect].
- A process-wide `RelayCache` (a `LazyLock`); a UDP socket connected (nothing sent) to read the route to a cached relay [mod.rs:CACHE, route_to].
- Allocations are released with a Refresh (LIFETIME 0) after the probe [allocate.rs:AllocateProbe::on_answer].
- `TlsShim::start` binds `127.0.0.1:0` and spawns a router task; `Drop` aborts it and closes every stream [tls.rs:TlsShim].
- `tracing` logs at info, warn, debug and trace levels.

## Verification
- Run: `cargo test -p calling`
