//! LAN discovery and manual connection candidates. Transport must authenticate the selected peer.

use mdns_sd::{
    DaemonStatus, IfKind, IfPredicate, Receiver, ScopedIp, ServiceDaemon, ServiceEvent,
    ServiceInfo, TryRecvError, UnregisterStatus,
};
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6, TcpListener, ToSocketAddrs};
use std::time::Duration;

pub const SERVICE_TYPE: &str = "_tetituts._tcp.local.";
const MAX_EVENTS_PER_POLL: usize = 32;
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualEndpoint(Endpoint);

#[derive(Clone, Debug, Eq, PartialEq)]
enum Endpoint {
    Socket(SocketAddr),
    Dns { host: String, port: u16 },
}

impl ManualEndpoint {
    /// Parses IPv4, a DNS hostname, or IPv6. An IPv6 port requires brackets.
    /// A bracketed IPv6 literal can carry an OS interface index, such as `[fe80::1%4]:1234`.
    pub fn parse(input: &str, default_port: u16) -> io::Result<Self> {
        let input = input.trim();
        let endpoint = if let Some(bracketed) = input.strip_prefix('[') {
            let (host, suffix) = bracketed
                .split_once(']')
                .ok_or_else(|| invalid("missing closing IPv6 bracket"))?;
            let port = if suffix.is_empty() {
                nonzero_port(default_port)?
            } else {
                parse_port(
                    suffix
                        .strip_prefix(':')
                        .ok_or_else(|| invalid("invalid IPv6 port"))?,
                )?
            };
            let (host, scope_id) = match host.split_once('%') {
                Some((host, scope)) => (
                    host,
                    scope
                        .parse::<u32>()
                        .ok()
                        .filter(|index| *index != 0 && scope.bytes().all(|b| b.is_ascii_digit()))
                        .ok_or_else(|| invalid("IPv6 scope must be a nonzero interface index"))?,
                ),
                None => (host, 0),
            };
            let ip = host
                .parse::<Ipv6Addr>()
                .map_err(|_| invalid("invalid IPv6 address"))?;
            Endpoint::Socket(SocketAddrV6::new(ip, port, 0, scope_id).into())
        } else if let Ok(ip) = input.parse::<IpAddr>() {
            Endpoint::Socket(SocketAddr::new(ip, nonzero_port(default_port)?))
        } else {
            let (host, port) = match input.split_once(':') {
                Some((host, port)) => (host, parse_port(port)?),
                None => (input, nonzero_port(default_port)?),
            };
            if let Ok(ip) = host.parse::<IpAddr>() {
                Endpoint::Socket(SocketAddr::new(ip, port))
            } else {
                if !valid_hostname(host) || host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                    return Err(invalid("invalid DNS hostname"));
                }
                Endpoint::Dns {
                    host: host.to_ascii_lowercase(),
                    port,
                }
            }
        };
        Ok(Self(endpoint))
    }

    /// Uses the OS resolver for hostnames and preserves its address preference.
    pub fn resolve(&self) -> io::Result<Vec<SocketAddr>> {
        match &self.0 {
            Endpoint::Socket(address) => Ok(vec![*address]),
            Endpoint::Dns { host, port } => {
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
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn parse_port(port: &str) -> io::Result<u16> {
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("invalid TCP port"));
    }
    nonzero_port(port.parse().map_err(|_| invalid("invalid TCP port"))?)
}

fn nonzero_port(port: u16) -> io::Result<u16> {
    if port == 0 {
        return Err(invalid("TCP port must be nonzero"));
    }
    Ok(port)
}

fn valid_hostname(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A transient DNS-SD candidate. Its display name and addresses are supplied by the LAN.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscoveredPeer {
    pub fullname: String,
    pub name: String,
    pub addresses: Vec<SocketAddr>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiscoveryChange {
    /// Inserts a candidate or replaces the address set for an existing fullname.
    Upsert(DiscoveredPeer),
    /// The daemon withdrew or expired the service. Discard that discovery entry.
    Removed(String),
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
            Some(DiscoveryChange::Upsert(DiscoveredPeer {
                fullname,
                name,
                addresses,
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
    if !usable_lan_address(ip) {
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

/// A service registration tied to a bound listener. Dropping it withdraws the service.
pub struct LanAdvertisement<'listener> {
    _listener: &'listener TcpListener,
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
            _listener: listener,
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

impl Drop for LanAdvertisement<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn service_info(address: SocketAddr, instance: &str, hostname: &str) -> io::Result<ServiceInfo> {
    if instance.trim().is_empty() || instance.len() > 63 || instance.chars().any(char::is_control) {
        return Err(invalid("invalid DNS-SD instance name"));
    }
    let hostname = hostname.to_ascii_lowercase();
    if !hostname.ends_with(".local.") || !valid_hostname(&hostname) {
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
            Endpoint::Dns {
                host: "pc.example.".into(),
                port: 9999
            },
        );
        assert_eq!(
            ManualEndpoint::parse("localhost", 24832).unwrap().0,
            Endpoint::Dns {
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
}
