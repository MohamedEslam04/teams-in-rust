//! Which local addresses a media session binds and gathers candidates on.
//!
//! webrtc-rs expands a wildcard bind (`0.0.0.0:0`) into one socket per interface address, and
//! gathers a host candidate, a STUN binding and a TURN allocation on each. On a machine with
//! Docker, libvirt or similar that is a dozen bridges (`docker0`, `br-…`, `virbr0`, `veth…`) no
//! peer can ever reach: seven allocations where one is needed, and gathering that waits on the
//! slowest of them. On a calling network stall it ran past the 10 s wait and the answer to Teams'
//! re-offer went out late enough for Teams to end the call (calls audit, 2026-12-16).
//!
//! [`Bind`] is the address list's own `ToSocketAddrs`: a wildcard becomes the real interfaces
//! only, a concrete address is bound as given. It is resolved again on every bind, so an ICE
//! restart after a network change still follows the interfaces that exist then.
//!
//! Interfaces that stay: Ethernet, Wi-Fi, and every VPN or tunnel (`tun`, `wg`, `tailscale`,
//! `CloudflareWARP`, `ppp`, `utun`…), since a call may only work over one of those. Windows
//! reports no interface names, so nothing is dropped there.

use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

/// Name prefixes of interfaces that only link a host to its own containers or virtual machines.
/// Compared case-insensitively. A VPN's prefix never belongs here.
const VIRTUAL_PREFIXES: &[&str] = &[
    // Docker, Podman, containerd, Kubernetes networking.
    "docker", "br-", "veth", "podman", "cni", "flannel", "cali", "cilium", "weave", "kube",
    // libvirt, LXC, LXD, QEMU.
    "virbr", "vnet", "lxcbr", "lxdbr", // VirtualBox, VMware.
    "vboxnet", "vmnet",
    // macOS: the VM and Internet Sharing bridges, and the peer-to-peer and tunnel links no call
    // uses.
    "bridge", "vmenet", "vnic", "awdl", "llw", "anpi",
];

/// Whether an interface called `name` only reaches this host's own containers or VMs.
pub(crate) fn is_virtual_interface(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    VIRTUAL_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// The addresses a wildcard bind of `wildcard`'s family expands into, among `interfaces` (name,
/// address): not loopback, link-local or virtual, each once. Empty when none is left (the caller
/// then keeps the wildcard, so a machine with only virtual interfaces still binds something).
pub(crate) fn real_addrs(interfaces: &[(String, IpAddr)], wildcard: SocketAddr) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for (name, ip) in interfaces {
        if ip.is_ipv4() != wildcard.is_ipv4()
            || ip.is_loopback()
            || ip.is_unspecified()
            || is_link_local(ip)
            || is_virtual_interface(name)
        {
            continue;
        }
        let addr = SocketAddr::new(*ip, wildcard.port());
        if !out.contains(&addr) {
            out.push(addr);
        }
    }
    out
}

/// Link-local unicast: `169.254.0.0/16` and `fe80::/10` (the latter means nothing to a peer
/// without its scope id).
fn is_link_local(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_link_local(),
        IpAddr::V6(ip) => (ip.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// One entry of [`crate::media::MediaOptions::udp_addrs`], as webrtc-rs resolves it at every bind.
#[derive(Debug, Clone)]
pub(crate) struct Bind(pub String);

impl ToSocketAddrs for Bind {
    type Iter = std::vec::IntoIter<SocketAddr>;

    fn to_socket_addrs(&self) -> io::Result<Self::Iter> {
        let resolved: Vec<SocketAddr> = self.0.to_socket_addrs()?.collect();
        let mut out = Vec::with_capacity(resolved.len());
        for addr in resolved {
            if !addr.ip().is_unspecified() {
                out.push(addr);
                continue;
            }
            let found = match rtc::shared::ifaces::ifaces() {
                Ok(list) => list
                    .into_iter()
                    .filter_map(|i| i.addr.map(|a| (i.name, a.ip())))
                    .collect::<Vec<_>>(),
                // Nothing to enumerate from: leave the wildcard to webrtc-rs, which says so.
                Err(_) => Vec::new(),
            };
            let real = real_addrs(&found, addr);
            if real.is_empty() {
                out.push(addr);
            } else {
                let dropped = found
                    .iter()
                    .filter(|(n, ip)| ip.is_ipv4() == addr.is_ipv4() && is_virtual_interface(n))
                    .count();
                if dropped > 0 {
                    tracing::debug!(
                        kept = real.len(),
                        dropped,
                        "ICE: left virtual interfaces out of candidate gathering"
                    );
                }
                out.extend(real);
            }
        }
        Ok(out.into_iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ifs(list: &[(&str, &str)]) -> Vec<(String, IpAddr)> {
        list.iter()
            .map(|(n, ip)| ((*n).to_owned(), ip.parse().unwrap()))
            .collect()
    }

    fn v4() -> SocketAddr {
        "0.0.0.0:0".parse().unwrap()
    }

    #[test]
    fn container_and_vm_bridges_are_virtual() {
        for name in [
            "docker0",
            "br-0a1b2c3d4e5f",
            "veth1a2b3c",
            "virbr0",
            "vnet3",
            "lxcbr0",
            "lxdbr0",
            "podman1",
            "cni0",
            "flannel.1",
            "cali1234",
            "vboxnet0",
            "vmnet8",
            "vmenet0",
            "awdl0",
            "DOCKER0",
        ] {
            assert!(is_virtual_interface(name), "{name}");
        }
    }

    #[test]
    fn real_networks_and_vpns_are_kept() {
        for name in [
            "eth0",
            "enp3s0",
            "eno1",
            "wlan0",
            "wlp2s0",
            "en0",
            "br0", // a plain LAN bridge, not Docker's `br-<id>`
            "bond0",
            "tun0",
            "tap0",
            "wg0",
            "tailscale0",
            "utun4",
            "ppp0",
            "nordlynx",
            "zt5u4abcde",
            "CloudflareWARP",
            "",
        ] {
            assert!(!is_virtual_interface(name), "{name:?}");
        }
    }

    #[test]
    fn only_real_interfaces_are_bound() {
        let found = ifs(&[
            ("lo", "127.0.0.1"),
            ("wlan0", "192.0.2.10"),
            ("docker0", "172.17.0.1"),
            ("br-0a1b2c3d4e5f", "172.18.0.1"),
            ("virbr0", "192.168.122.1"),
            ("veth9", "169.254.3.4"),
        ]);
        assert_eq!(
            real_addrs(&found, v4()),
            vec!["192.0.2.10:0".parse::<SocketAddr>().unwrap()]
        );
    }

    #[test]
    fn a_vpn_next_to_the_lan_is_kept() {
        let found = ifs(&[
            ("eth0", "192.0.2.10"),
            ("CloudflareWARP", "198.51.100.2"),
            ("wg0", "203.0.113.5"),
            ("docker0", "172.17.0.1"),
        ]);
        let got = real_addrs(&found, v4());
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(!got.iter().any(|a| a.ip().to_string() == "172.17.0.1"));
    }

    #[test]
    fn the_family_and_port_follow_the_wildcard() {
        let found = ifs(&[
            ("eth0", "192.0.2.10"),
            ("eth0", "2001:db8::10"),
            ("eth0", "fe80::1"),
            ("docker0", "2001:db8:1::1"),
        ]);
        assert_eq!(
            real_addrs(&found, "[::]:0".parse().unwrap()),
            vec!["[2001:db8::10]:0".parse::<SocketAddr>().unwrap()]
        );
        assert_eq!(
            real_addrs(&found, "0.0.0.0:5000".parse().unwrap()),
            vec!["192.0.2.10:5000".parse::<SocketAddr>().unwrap()]
        );
    }

    #[test]
    fn an_address_listed_twice_is_bound_once() {
        let found = ifs(&[("eth0", "192.0.2.10"), ("eth0", "192.0.2.10")]);
        assert_eq!(real_addrs(&found, v4()).len(), 1);
    }

    #[test]
    fn nothing_real_left_gives_nothing_so_the_wildcard_stays() {
        let found = ifs(&[("lo", "127.0.0.1"), ("docker0", "172.17.0.1")]);
        assert!(real_addrs(&found, v4()).is_empty());
        // A machine whose interfaces are all unnamed (Windows) keeps every address.
        let unnamed = ifs(&[("", "192.0.2.10"), ("", "172.17.0.1")]);
        assert_eq!(real_addrs(&unnamed, v4()).len(), 2);
    }

    #[test]
    fn a_concrete_address_is_bound_as_given() {
        let got: Vec<SocketAddr> = Bind("127.0.0.1:0".into())
            .to_socket_addrs()
            .unwrap()
            .collect();
        assert_eq!(got, vec!["127.0.0.1:0".parse::<SocketAddr>().unwrap()]);
        // Even a bridge address: the caller asked for it by name.
        let got: Vec<SocketAddr> = Bind("172.17.0.1:7".into())
            .to_socket_addrs()
            .unwrap()
            .collect();
        assert_eq!(got, vec!["172.17.0.1:7".parse::<SocketAddr>().unwrap()]);
    }

    #[test]
    fn a_wildcard_never_resolves_to_a_virtual_or_loopback_address_on_this_machine() {
        let all: Vec<(String, IpAddr)> = rtc::shared::ifaces::ifaces()
            .map(|l| {
                l.into_iter()
                    .filter_map(|i| i.addr.map(|a| (i.name, a.ip())))
                    .collect()
            })
            .unwrap_or_default();
        let got: Vec<SocketAddr> = Bind("0.0.0.0:0".into())
            .to_socket_addrs()
            .unwrap()
            .collect();
        assert!(!got.is_empty());
        for addr in got.iter().filter(|a| !a.ip().is_unspecified()) {
            assert!(!addr.ip().is_loopback(), "{addr}");
            let names: Vec<&String> = all
                .iter()
                .filter(|(_, ip)| *ip == addr.ip())
                .map(|(n, _)| n)
                .collect();
            assert!(
                names.iter().all(|n| !is_virtual_interface(n)),
                "{addr} on {names:?}"
            );
        }
    }
}
