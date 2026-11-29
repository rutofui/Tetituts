//! LAN discovery and manual connection candidates. Transport must authenticate the selected peer.

use crate::routes::{is_tailscale_addr, valid_host, RouteTarget};
use mdns_sd::{
    DaemonStatus, IfKind, IfPredicate, Receiver, ScopedIp, ServiceDaemon, ServiceEvent,
    ServiceInfo, TryRecvError, UnregisterStatus,
};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr, SocketAddrV6, TcpListener, ToSocketAddrs};
use std::time::Duration;

pub const SERVICE_TYPE: &str = "_tetituts._tcp.local.";
/// Upper bound on simultaneously tracked LAN candidates (same bound as the desktop shell).
pub const MAX_CANDIDATES: usize = 64;
/// TXT `v` value written by `LanAdvertisement::start_wildcard`.
const TXT_VERSION: &str = "2";
const MAX_EVENTS_PER_POLL: usize = 32;
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// A manually entered peer address. Wraps [`RouteTarget`]: the grammar is exactly
/// [`RouteTarget::parse_input`], shared with `routes` and the route book.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualEndpoint(RouteTarget);

impl ManualEndpoint {
    /// Parses IPv4, a DNS hostname, or IPv6 with the shared `routes` input grammar. An IPv6
    /// port requires brackets; a bracketed literal can carry an OS interface index, such as
    /// `[fe80::1%4]:1234`. Errors are `InvalidInput` carrying the `RouteParseError` text.
    pub fn parse(input: &str, default_port: u16) -> io::Result<Self> {
        RouteTarget::parse_input(input, default_port)
            .map(Self)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
    }

    /// The parsed target, ready to store in a `RouteBook` without re-parsing.
    pub fn target(&self) -> &RouteTarget {
        &self.0
    }

    /// Uses the OS resolver for hostnames and preserves its address preference.
    pub fn resolve(&self) -> io::Result<Vec<SocketAddr>> {
        match &self.0 {
            RouteTarget::Ip(address) => Ok(vec![*address]),
            RouteTarget::Host { host, port } => {
                let mut addresses = Vec::new();
                for address in (host.as_str(), *port).to_socket_addrs()? {
                    if !addresses.contains(&address) {
                        addresses.push(address);
                    }
                }
                if addresses.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrNotAvailable,
                        "hostname returned no addresses",
                    ));
                }
                Ok(addresses)
            }
            RouteTarget::Ble(_) => Err(invalid("BLE target cannot be resolved to a socket")),
        }
    }
}

impl From<ManualEndpoint> for RouteTarget {
    fn from(endpoint: ManualEndpoint) -> Self {
        endpoint.0
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn nonzero_port(port: u16) -> io::Result<u16> {
    if port == 0 {
        return Err(invalid("TCP port must be nonzero"));
    }
    Ok(port)
}

/// A transient DNS-SD candidate. Its display name and addresses are supplied by the LAN.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscoveredPeer {
    pub fullname: String,
    pub name: String,
    pub addresses: Vec<SocketAddr>,
    /// First 8 lowercase hex digits of the peer's device id, from TXT `id` when it is exactly
    /// 8 hex digits and TXT `v` is present. `None` for legacy advertisements without TXT.
    pub id8: Option<String>,
}

impl DiscoveredPeer {
    /// True when this candidate advertises `own_id8` (case-insensitive), i.e. it is this device.
    pub fn is_self(&self, own_id8: &str) -> bool {
        self.id8
            .as_deref()
            .is_some_and(|id8| id8.eq_ignore_ascii_case(own_id8))
    }
}

/// The 8 lowercase hex digits (first 4 bytes) of a device id, as advertised in TXT `id`.
pub fn id8_of(id: &crate::proto::DeviceId) -> String {
    id[..4].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn valid_id8(id8: &str) -> bool {
    id8.len() == 8 && id8.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiscoveryChange {
    /// Inserts a candidate or replaces the address set for an existing fullname.
    Upsert(DiscoveredPeer),
    /// The daemon withdrew or expired the service. Discard that discovery entry.
    Removed(String),
}

/// Transient LAN candidates keyed by `fullname`, bounded by `MAX_CANDIDATES`.
///
/// Known limits (L-12): the `<name> (2)` rename that mdns-sd performs on an instance
/// conflict is not yet proven on real multicast. A resolved entry with the same fullname
/// overwrites the older `id8` (DNS-SD semantics; accepted).
#[derive(Clone, Debug, Default)]
pub struct LanCandidates {
    peers: BTreeMap<String, DiscoveredPeer>,
}

impl LanCandidates {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one change and returns whether the candidate set changed. A new candidate is
    /// rejected when the set is full; updating an existing one is always accepted.
    pub fn apply(&mut self, change: DiscoveryChange) -> bool {
        match change {
            DiscoveryChange::Upsert(peer) => {
                if let Some(existing) = self.peers.get_mut(&peer.fullname) {
                    if *existing == peer {
                        return false;
                    }
                    *existing = peer;
                    return true;
                }
                if self.peers.len() >= MAX_CANDIDATES {
                    return false;
                }
                self.peers.insert(peer.fullname.clone(), peer);
                true
            }
            DiscoveryChange::Removed(fullname) => self.peers.remove(&fullname).is_some(),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &DiscoveredPeer> {
        self.peers.values()
    }

    pub fn len(&self) -> usize {
        self.peers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }
}

/// Owns one independent browse operation. Discard its candidates when it stops.
pub struct LanBrowser {
    daemon: Option<ServiceDaemon>,
    events: Receiver<ServiceEvent>,
}

impl LanBrowser {
    pub fn start() -> io::Result<Self> {
        let daemon = ServiceDaemon::new().map_err(io::Error::other)?;
        match daemon.browse(SERVICE_TYPE) {
            Ok(events) => Ok(Self {
                daemon: Some(daemon),
                events,
            }),
            Err(error) => {
                let _ = shutdown(&daemon);
                Err(io::Error::other(error))
            }
        }
    }

    /// Examines a batch of pending events and returns the first candidate change, if any.
    /// Call again on the next poll if this batch had no candidate changes.
    /// The mDNS daemon applies record TTLs and handles DNS-SD goodbye packets.
    pub fn poll(&self) -> io::Result<Option<DiscoveryChange>> {
        for _ in 0..MAX_EVENTS_PER_POLL {
            match self.events.try_recv() {
                Ok(event) => {
                    if let Some(change) = discovery_change(event) {
                        return Ok(Some(change));
                    }
                }
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "mDNS browser stopped",
                    ));
                }
            }
        }
        Ok(None)
    }

    pub fn stop(mut self) -> io::Result<()> {
        self.close()
    }

    fn close(&mut self) -> io::Result<()> {
        if let Some(daemon) = self.daemon.take() {
            let stopped = daemon.stop_browse(SERVICE_TYPE).map_err(io::Error::other);
            let closed = shutdown(&daemon);
            stopped.and(closed)?;
        }
        Ok(())
    }
}

impl Drop for LanBrowser {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn discovery_change(event: ServiceEvent) -> Option<DiscoveryChange> {
    match event {
        ServiceEvent::ServiceResolved(service)
            if service.ty_domain.eq_ignore_ascii_case(SERVICE_TYPE) =>
        {
            let fullname = service.fullname.to_ascii_lowercase();
            let name = mdns_sd::instance_name_unescaped(&service.fullname);
            let mut addresses: Vec<_> = service
                .addresses
                .iter()
                .filter_map(|address| scoped_socket(address, service.port))
                .collect();
            if addresses.is_empty()
                || service.port == 0
                || name.is_empty()
                || name.chars().any(char::is_control)
            {
                return Some(DiscoveryChange::Removed(fullname));
            }
            addresses.sort_unstable();
            addresses.dedup();
            let id8 = service
                .get_property_val_str("v")
                .and_then(|_| service.get_property_val_str("id"))
                .map(str::to_ascii_lowercase)
                .filter(|id| valid_id8(id));
            Some(DiscoveryChange::Upsert(DiscoveredPeer {
                fullname,
                name,
                addresses,
                id8,
            }))
        }
        ServiceEvent::ServiceRemoved(ty, fullname) if ty.eq_ignore_ascii_case(SERVICE_TYPE) => {
            Some(DiscoveryChange::Removed(fullname.to_ascii_lowercase()))
        }
        _ => None,
    }
}

fn scoped_socket(address: &ScopedIp, port: u16) -> Option<SocketAddr> {
    let (ip, scope) = match address {
        ScopedIp::V4(ip) => ((*ip.addr()).into(), 0),
        ScopedIp::V6(ip) => (IpAddr::V6(*ip.addr()).to_canonical(), ip.scope_id().index),
        _ => return None,
    };
    // Tailscale has its own candidate source; keep its addresses out of LAN candidates.
    if !usable_lan_address(ip) || is_tailscale_addr(ip) {
        return None;
    }
    match ip {
        IpAddr::V6(ip) if ip.is_unicast_link_local() => {
            (scope != 0).then(|| SocketAddrV6::new(ip, port, 0, scope).into())
        }
        _ => Some(SocketAddr::new(ip, port)),
    }
}

fn usable_lan_address(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && ip != IpAddr::V4(std::net::Ipv4Addr::BROADCAST)
}

/// Whether an interface address may carry the wildcard advertisement: not loopback,
/// unspecified or multicast, and not in a Tailscale range (decided by range, not interface name).
fn advertisable_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    usable_lan_address(ip) && !is_tailscale_addr(ip)
}

/// Predicate handed to mdns-sd `disable_interface` by `start_wildcard`: true for interface
/// addresses that must NOT carry the advertisement (the exact negation of `advertisable_ip`).
fn excluded_interface_ip(ip: &IpAddr) -> bool {
    !advertisable_ip(*ip)
}

/// A service registration. Dropping it withdraws the service. `start` ties it to a bound
/// listener; `start_wildcard` has no borrowed listener.
pub struct LanAdvertisement<'listener> {
    _listener: Option<&'listener TcpListener>,
    daemon: Option<ServiceDaemon>,
    fullname: String,
}

impl<'listener> LanAdvertisement<'listener> {
    /// Requires a listener bound to a specific LAN address and a DNS-SD hostname
    /// such as `computer.local.`.
    pub fn start(
        listener: &'listener TcpListener,
        instance: &str,
        hostname: &str,
    ) -> io::Result<Self> {
        let address = listener.local_addr()?;
        let service = service_info(address, instance, hostname)?;
        let ip = address.ip().to_canonical();
        let scope = match address {
            SocketAddr::V6(address) => address.scope_id(),
            SocketAddr::V4(_) => 0,
        };
        let other_interfaces = IfKind::Predicate(IfPredicate::new(move |interface| {
            interface.ip() != ip || (ip.is_ipv6() && scope != 0 && interface.index != Some(scope))
        }));
        let daemon = ServiceDaemon::new().map_err(io::Error::other)?;
        let fullname = service.get_fullname().to_string();
        if let Err(error) = daemon
            .disable_interface(other_interfaces)
            .and_then(|()| daemon.register(service))
        {
            let _ = shutdown(&daemon);
            return Err(io::Error::other(error));
        }
        Ok(Self {
            _listener: Some(listener),
            daemon: Some(daemon),
            fullname,
        })
    }

    pub fn stop(mut self) -> io::Result<()> {
        self.close()
    }

    fn close(&mut self) -> io::Result<()> {
        if let Some(daemon) = self.daemon.take() {
            let withdrawn = daemon
                .unregister(&self.fullname)
                .map_err(io::Error::other)
                .and_then(|events| match events.recv_timeout(STOP_TIMEOUT) {
                    Ok(UnregisterStatus::OK | UnregisterStatus::NotFound) => Ok(()),
                    Err(error) => Err(io::Error::other(error)),
                });
            let closed = shutdown(&daemon);
            withdrawn.and(closed)?;
        }
        Ok(())
    }
}

impl LanAdvertisement<'static> {
    /// Advertises `name` on every interface address except loopback and Tailscale ranges
    /// (addresses follow the host automatically). The caller owns the listener on `port`.
    ///
    /// The instance name is `name` verbatim (the caller appends any `-<profile>` suffix).
    /// The host name is `tetituts-<id8>.local.`, so two instances on one host never share a
    /// host name even with equal `name`. TXT carries `v=2` and `id=<id8>`.
    ///
    /// Name conflicts (checked in mdns-sd 0.22.0 `conflict_handler`): the daemon probes the
    /// instance (SRV/TXT) and host (A/AAAA) names and, on a conflicting answer from another
    /// responder, renames the instance to `<name> (2)` (then `(3)`, ...) and the host to
    /// `-2`, `-3`. So equal `name`s do not clash silently, but the visible name may gain a
    /// ` (2)` suffix. Distinct `id8` keeps host names distinct, so only the instance renames.
    pub fn start_wildcard(
        port: u16,
        name: &str,
        id8: &str,
    ) -> io::Result<LanAdvertisement<'static>> {
        let service = wildcard_service_info(port, name, id8)?;
        let daemon = ServiceDaemon::new().map_err(io::Error::other)?;
        let fullname = service.get_fullname().to_string();
        let excluded = IfKind::Predicate(IfPredicate::new(|interface| {
            excluded_interface_ip(&interface.ip())
        }));
        if let Err(error) = daemon
            .disable_interface(excluded)
            .and_then(|()| daemon.register(service))
        {
            let _ = shutdown(&daemon);
            return Err(io::Error::other(error));
        }
        Ok(LanAdvertisement {
            _listener: None,
            daemon: Some(daemon),
            fullname,
        })
    }
}

impl Drop for LanAdvertisement<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn check_instance_name(instance: &str) -> io::Result<()> {
    if instance.trim().is_empty() || instance.len() > 63 || instance.chars().any(char::is_control) {
        return Err(invalid("invalid DNS-SD instance name"));
    }
    Ok(())
}

/// Builds the wildcard-address `ServiceInfo` (no daemon needed): auto addresses, unique
/// host `tetituts-<id8>.local.`, TXT `v=2` and `id=<id8>`.
fn wildcard_service_info(port: u16, name: &str, id8: &str) -> io::Result<ServiceInfo> {
    check_instance_name(name)?;
    if !valid_id8(id8) {
        return Err(invalid("id8 must be exactly 8 lowercase hex digits"));
    }
    let hostname = format!("tetituts-{id8}.local.");
    let info = ServiceInfo::new(
        SERVICE_TYPE,
        name,
        &hostname,
        (),
        nonzero_port(port)?,
        &[("v", TXT_VERSION), ("id", id8)][..],
    )
    .map_err(io::Error::other)?;
    Ok(info.enable_addr_auto())
}

fn service_info(address: SocketAddr, instance: &str, hostname: &str) -> io::Result<ServiceInfo> {
    check_instance_name(instance)?;
    let hostname = hostname.to_ascii_lowercase();
    if !hostname.ends_with(".local.") || !valid_host(&hostname) {
        return Err(invalid("DNS-SD hostname must end with .local."));
    }
    let ip = address.ip().to_canonical();
    if !usable_lan_address(ip) {
        return Err(invalid("select a concrete unicast LAN listener address"));
    }
    if let (SocketAddr::V6(address), IpAddr::V6(ip)) = (address, ip) {
        if ip.is_unicast_link_local() && address.scope_id() == 0 {
            return Err(invalid(
                "link-local IPv6 listener requires an interface index",
            ));
        }
    }
    ServiceInfo::new(
        SERVICE_TYPE,
        instance,
        &hostname,
        ip,
        nonzero_port(address.port())?,
        None,
    )
    .map_err(io::Error::other)
}

fn shutdown(daemon: &ServiceDaemon) -> io::Result<()> {
    let events = daemon.shutdown().map_err(io::Error::other)?;
    match events.recv_timeout(STOP_TIMEOUT) {
        Ok(DaemonStatus::Shutdown) => Ok(()),
        Ok(_) => Err(io::Error::other("mDNS daemon is still running")),
        Err(error) => Err(io::Error::other(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manual_literals_dns_and_default_ports() {
        for (input, expected) in [
            ("192.0.2.10", "192.0.2.10:24832"),
            ("192.0.2.10:9999", "192.0.2.10:9999"),
            ("2001:db8::1", "[2001:db8::1]:24832"),
            ("[::1]", "[::1]:24832"),
            (" [fe80::1%7]:9999 ", "[fe80::1%7]:9999"),
        ] {
            assert_eq!(
                ManualEndpoint::parse(input, 24832)
                    .unwrap()
                    .resolve()
                    .unwrap(),
                vec![expected.parse::<SocketAddr>().unwrap()],
            );
        }
        assert_eq!(
            ManualEndpoint::parse("PC.Example.:9999", 24832).unwrap().0,
            RouteTarget::Host {
                host: "pc.example".into(),
                port: 9999
            },
        );
        assert_eq!(
            ManualEndpoint::parse("localhost", 24832).unwrap().0,
            RouteTarget::Host {
                host: "localhost".into(),
                port: 24832
            },
        );
    }

    #[test]
    fn rejects_invalid_manual_endpoints() {
        for input in [
            "",
            "a..b",
            "-abc",
            "abc-",
            "abc:0",
            "abc:65536",
            "abc:+80",
            "abc:",
            "https://example.com",
            "user@example.com",
            "999.0.0.1",
            "[192.0.2.1]:99",
            "[::1",
            "[::1]99",
            "[fe80::1%0]",
            "[fe80::1%en0]",
            "[::1]:80:90",
        ] {
            assert_eq!(
                ManualEndpoint::parse(input, 24832).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{input}"
            );
        }
        assert!(ManualEndpoint::parse("192.0.2.10", 0).is_err());
        assert!(ManualEndpoint::parse("192.0.2.10:9999", 0).is_ok());
    }

    #[test]
    fn manual_endpoint_matches_shared_route_grammar() {
        for &(input, port, expected) in crate::routes::input_grammar_cases() {
            let parsed = ManualEndpoint::parse(input, port);
            assert_eq!(parsed.is_ok(), expected.is_some(), "{input}");
            match (parsed, expected) {
                (Ok(endpoint), Some(canonical)) => {
                    assert_eq!(endpoint.target().to_string(), canonical, "{input}");
                    assert_eq!(
                        canonical.parse::<RouteTarget>().as_ref(),
                        Ok(endpoint.target()),
                        "{input}"
                    );
                    assert_eq!(RouteTarget::from(endpoint.clone()), *endpoint.target());
                }
                (Err(error), None) => {
                    assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{input}")
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn manual_endpoint_reviewer_probes() {
        let shown = |input: &str| {
            ManualEndpoint::parse(input, 24832)
                .map(|e| e.target().to_string())
                .ok()
        };
        assert_eq!(
            shown("mac.tail1.ts.net.:24832").as_deref(),
            Some("mac.tail1.ts.net:24832")
        );
        assert_eq!(shown("fe80::1").as_deref(), Some("[fe80::1]:24832"));
        assert_eq!(shown("Mac.local").as_deref(), Some("mac.local:24832"));
        assert_eq!(shown("-bad:80"), None);
        assert_eq!(shown("a_b.local:80"), None);
        assert_eq!(
            ManualEndpoint::parse("ble:80", 24832).unwrap().0,
            RouteTarget::Host {
                host: "ble".into(),
                port: 80
            }
        );
        let ble = ManualEndpoint(RouteTarget::Ble("x".into()));
        assert_eq!(
            ble.resolve().unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn maps_resolved_updates_and_withdrawals_without_multicast() {
        let original = service_info("192.0.2.8:24832".parse().unwrap(), "Desk.PC", "desk.local.")
            .unwrap()
            .as_resolved_service();
        let fullname = original.fullname.to_ascii_lowercase();
        assert!(original.txt_properties.iter().next().is_none());
        let resolved = |service| discovery_change(ServiceEvent::ServiceResolved(Box::new(service)));
        assert_eq!(
            resolved(original.clone()),
            Some(DiscoveryChange::Upsert(DiscoveredPeer {
                fullname: fullname.clone(),
                name: "Desk.PC".into(),
                addresses: vec!["192.0.2.8:24832".parse().unwrap()],
                id8: None,
            }))
        );
        let mut updated = original;
        updated.addresses.clear();
        for host in [
            "2001:db8::1",
            "127.0.0.1",
            "ff02::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:0.0.0.0",
            "::ffff:255.255.255.255",
            "::ffff:224.0.0.1",
            "::ffff:192.0.2.8",
            "192.0.2.8",
        ] {
            updated
                .addresses
                .insert(ScopedIp::from(host.parse::<IpAddr>().unwrap()));
        }
        assert_eq!(
            resolved(updated.clone()),
            Some(DiscoveryChange::Upsert(DiscoveredPeer {
                fullname: fullname.clone(),
                name: "Desk.PC".into(),
                addresses: vec![
                    "192.0.2.8:24832".parse().unwrap(),
                    "[2001:db8::1]:24832".parse().unwrap(),
                ],
                id8: None,
            }))
        );
        updated.port = 0;
        assert_eq!(
            resolved(updated),
            Some(DiscoveryChange::Removed(fullname.clone()))
        );
        let event =
            ServiceEvent::ServiceRemoved(SERVICE_TYPE.into(), fullname.to_ascii_uppercase());
        assert_eq!(
            discovery_change(event),
            Some(DiscoveryChange::Removed(fullname))
        );
    }

    #[test]
    fn advertisements_follow_the_bound_address_and_port() {
        let exact = service_info("192.0.2.8:1234".parse().unwrap(), "Desk", "desk.local.").unwrap();
        assert_eq!(exact.get_port(), 1234);
        assert!(!exact.is_addr_auto());
        assert_eq!(
            exact.as_resolved_service().addresses,
            [ScopedIp::from("192.0.2.8".parse::<IpAddr>().unwrap())]
                .into_iter()
                .collect(),
        );

        for input in [
            "0.0.0.0:1234",
            "[::]:1234",
            "127.0.0.1:1234",
            "224.0.0.1:1234",
            "255.255.255.255:1234",
            "[::ffff:127.0.0.1]:1234",
            "[::ffff:0.0.0.0]:1234",
            "[fe80::1]:1234",
        ] {
            assert!(
                service_info(input.parse().unwrap(), "Desk", "desk.local.").is_err(),
                "{input}"
            );
        }
        assert!(service_info("192.0.2.8:1234".parse().unwrap(), "Desk", "desk.example.").is_err());
    }

    fn upsert_for(service: ServiceInfo) -> DiscoveredPeer {
        match discovery_change(ServiceEvent::ServiceResolved(Box::new(
            service.as_resolved_service(),
        ))) {
            Some(DiscoveryChange::Upsert(peer)) => peer,
            other => panic!("expected upsert, got {other:?}"),
        }
    }

    fn wildcard_peer(name: &str, id8: &str, ip: &str, port: u16) -> DiscoveredPeer {
        let mut resolved = wildcard_service_info(port, name, id8)
            .unwrap()
            .as_resolved_service();
        resolved
            .addresses
            .insert(ScopedIp::from(ip.parse::<IpAddr>().unwrap()));
        match discovery_change(ServiceEvent::ServiceResolved(Box::new(resolved))) {
            Some(DiscoveryChange::Upsert(peer)) => peer,
            other => panic!("expected upsert, got {other:?}"),
        }
    }

    #[test]
    fn wildcard_info_has_unique_host_txt_and_valid_names() {
        for name in ["Laptop Agnes", "Laptop Ägnes 💻", "Desk.PC", "a", "  x "] {
            let info = wildcard_service_info(24832, name, "0a1b2c3d").unwrap();
            assert_eq!(info.get_hostname(), "tetituts-0a1b2c3d.local.", "{name}");
            assert!(valid_host(info.get_hostname()));
            assert!(info.is_addr_auto());
            assert_eq!(info.get_port(), 24832);
            assert_eq!(info.get_property_val_str("v"), Some("2"));
            assert_eq!(info.get_property_val_str("id"), Some("0a1b2c3d"));
            let resolved = info.as_resolved_service();
            assert_eq!(mdns_sd::instance_name_unescaped(&resolved.fullname), name);
        }
        // Same name, different id8: host names differ.
        let a = wildcard_service_info(1, "Same", "00000001").unwrap();
        let b = wildcard_service_info(1, "Same", "00000002").unwrap();
        assert_ne!(a.get_hostname(), b.get_hostname());
        // 63 bytes of UTF-8 is fine, 64 is not.
        assert!(wildcard_service_info(1, &"a".repeat(63), "00000001").is_ok());
        for bad in ["", "   ", "tab\there", "nl\n", &"a".repeat(64)] {
            assert_eq!(
                wildcard_service_info(1, bad, "00000001")
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput,
                "{bad:?}"
            );
        }
        assert_eq!(
            wildcard_service_info(0, "x", "00000001")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn wildcard_rejects_invalid_id8() {
        for bad in [
            "",
            "0a1b2c3",
            "0a1b2c3d4",
            "0A1B2C3D",
            "0a1b2c3g",
            "0a1b 2c3",
            "ääää",
        ] {
            assert_eq!(
                wildcard_service_info(1, "x", bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn browser_reads_id8_from_txt() {
        let peer = wildcard_peer("Desk", "0a1b2c3d", "192.0.2.8", 24832);
        assert_eq!(peer.id8.as_deref(), Some("0a1b2c3d"));
        assert_eq!(peer.name, "Desk");

        let with_txt = |props: &[(&str, &str)]| {
            upsert_for(
                ServiceInfo::new(
                    SERVICE_TYPE,
                    "Desk",
                    "desk.local.",
                    "192.0.2.8",
                    24832,
                    props,
                )
                .unwrap(),
            )
            .id8
        };
        assert_eq!(
            with_txt(&[("v", "2"), ("id", "0A1B2C3D")]).as_deref(),
            Some("0a1b2c3d")
        );
        for props in [
            &[("v", "2"), ("id", "0a1b2c3")][..],
            &[("v", "2"), ("id", "0a1b2c3dd")][..],
            &[("v", "2"), ("id", "zzzzzzzz")][..],
            &[("v", "2")][..],
            &[("id", "0a1b2c3d")][..],
            &[][..],
        ] {
            assert_eq!(with_txt(props), None, "{props:?}");
        }
    }

    #[test]
    fn is_self_and_id8_of() {
        let mut id = [0u8; 32];
        id[..4].copy_from_slice(&[0x0A, 0x1B, 0x2C, 0xD3]);
        id[4] = 0xff;
        assert_eq!(id8_of(&id), "0a1b2cd3");
        assert_eq!(id8_of(&[0; 32]), "00000000");
        let peer = wildcard_peer("Desk", "0a1b2c3d", "192.0.2.8", 1);
        assert!(peer.is_self("0a1b2c3d"));
        assert!(peer.is_self("0A1B2C3D"));
        assert!(!peer.is_self("0a1b2c3e"));
        let legacy = DiscoveredPeer { id8: None, ..peer };
        assert!(!legacy.is_self("0a1b2c3d"));
    }

    #[test]
    fn same_host_two_ids_are_two_candidates() {
        let mut candidates = LanCandidates::new();
        // mdns-sd renames a conflicting instance to "<name> (2)", so the realistic case is
        // equal base name, distinct fullnames, same address and port, different id8.
        let a = wildcard_peer("Desk", "00000001", "192.0.2.8", 24832);
        let b = wildcard_peer("Desk (2)", "00000002", "192.0.2.8", 24832);
        assert_ne!(a.fullname, b.fullname);
        assert!(candidates.apply(DiscoveryChange::Upsert(a.clone())));
        assert!(candidates.apply(DiscoveryChange::Upsert(b)));
        assert_eq!(candidates.len(), 2);
        let ids: Vec<_> = candidates.iter().filter_map(|p| p.id8.clone()).collect();
        assert_eq!(ids.len(), 2);
        assert!(candidates.iter().any(|p| p.is_self("00000001")));
        assert!(candidates.iter().any(|p| p.is_self("00000002")));
        // Same fullname is one candidate (key is fullname).
        let same_name = wildcard_peer("Desk", "00000003", "192.0.2.8", 24832);
        assert!(candidates.apply(DiscoveryChange::Upsert(same_name)));
        assert_eq!(candidates.len(), 2);
        let first = candidates.iter().next().unwrap().clone();
        assert!(!candidates.apply(DiscoveryChange::Upsert(first)));
        assert!(candidates.apply(DiscoveryChange::Removed(a.fullname.clone())));
        assert!(!candidates.apply(DiscoveryChange::Removed(a.fullname)));
        assert_eq!(candidates.len(), 1);
    }

    #[test]
    fn candidates_are_bounded_but_existing_ones_update() {
        let mut candidates = LanCandidates::new();
        let peer = |n: usize, port: u16| DiscoveredPeer {
            fullname: format!("p{n:03}._tetituts._tcp.local."),
            name: format!("p{n}"),
            addresses: vec![SocketAddr::new("192.0.2.1".parse().unwrap(), port)],
            id8: None,
        };
        for n in 0..MAX_CANDIDATES {
            assert!(candidates.apply(DiscoveryChange::Upsert(peer(n, 1))));
        }
        assert_eq!(candidates.len(), MAX_CANDIDATES);
        assert!(!candidates.apply(DiscoveryChange::Upsert(peer(MAX_CANDIDATES, 1))));
        assert_eq!(candidates.len(), MAX_CANDIDATES);
        assert!(candidates.apply(DiscoveryChange::Upsert(peer(3, 2))));
        assert_eq!(candidates.len(), MAX_CANDIDATES);
        assert!(candidates.apply(DiscoveryChange::Removed(peer(0, 1).fullname)));
        assert!(candidates.apply(DiscoveryChange::Upsert(peer(MAX_CANDIDATES, 1))));
        assert_eq!(candidates.len(), MAX_CANDIDATES);
    }

    #[test]
    fn advertisable_ip_excludes_loopback_and_tailscale_by_range() {
        for ok in [
            "192.0.2.8",
            "10.1.2.3",
            "100.63.255.255",
            "100.128.0.1",
            "2001:db8::1",
            "fe80::1",
        ] {
            assert!(advertisable_ip(ok.parse().unwrap()), "{ok}");
        }
        for bad in [
            "127.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "::ffff:100.100.1.1",
            "fd7a:115c:a1e0::1",
            "fd7a:115c:a1e0:ab12::7",
        ] {
            assert!(!advertisable_ip(bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn excluded_interface_ip_is_negation_of_advertisable() {
        for excluded in [
            "127.0.0.1",
            "::1",
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "100.64.0.1",
            "fd7a:115c:a1e0::1",
        ] {
            assert!(
                excluded_interface_ip(&excluded.parse().unwrap()),
                "{excluded}"
            );
        }
        for kept in ["192.168.1.5", "10.1.2.3", "fe80::1", "2001:db8::1"] {
            assert!(!excluded_interface_ip(&kept.parse().unwrap()), "{kept}");
        }
    }

    #[test]
    fn browser_drops_tailscale_addresses_from_lan_candidates() {
        let mut resolved = wildcard_service_info(24832, "Desk", "0a1b2c3d")
            .unwrap()
            .as_resolved_service();
        for ip in ["100.101.102.103", "fd7a:115c:a1e0::5", "192.0.2.8"] {
            resolved
                .addresses
                .insert(ScopedIp::from(ip.parse::<IpAddr>().unwrap()));
        }
        let Some(DiscoveryChange::Upsert(peer)) =
            discovery_change(ServiceEvent::ServiceResolved(Box::new(resolved.clone())))
        else {
            panic!("expected upsert");
        };
        assert_eq!(
            peer.addresses,
            vec!["192.0.2.8:24832".parse::<SocketAddr>().unwrap()]
        );
        resolved
            .addresses
            .retain(|a| a.to_ip_addr() != "192.0.2.8".parse::<IpAddr>().unwrap());
        assert!(matches!(
            discovery_change(ServiceEvent::ServiceResolved(Box::new(resolved))),
            Some(DiscoveryChange::Removed(_))
        ));
    }
}
