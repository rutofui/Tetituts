//! Alamat yang benar-benar bisa ditempel di komputer lain, termasuk LAN tanpa gateway.

use super::*;
use std::net::UdpSocket;

// UDP connect memilih alamat sumber tanpa mengirim paket. Pilihan ini hanya
// mengurutkan hasil. LAN langsung tanpa rute default tetap harus terlihat.
fn preferred_sources() -> Vec<IpAddr> {
    [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")]
        .into_iter()
        .filter_map(|(bind, probe)| {
            let socket = UdpSocket::bind(bind).ok()?;
            socket.connect(probe).ok()?;
            Some(socket.local_addr().ok()?.ip().to_canonical())
        })
        .collect()
}

fn candidates(
    ips: impl IntoIterator<Item = IpAddr>,
    preferred: &[IpAddr],
    port: u16,
    ipv6: bool,
) -> Vec<String> {
    let mut ips: Vec<_> = ips
        .into_iter()
        .map(|ip| ip.to_canonical())
        .filter(|ip| crate::discovery::advertisable_ip(*ip))
        // Scope ID IPv6 link-local milik antarmuka di pengirim tidak dapat
        // disalin ke komputer lain. IPv4 link-local tetap bisa digunakan.
        .filter(|ip| match ip {
            IpAddr::V4(_) => true,
            IpAddr::V6(ip) => ipv6 && !ip.is_unicast_link_local(),
        })
        .collect();
    ips.sort_unstable_by_key(|ip| (!preferred.contains(ip), ip.is_ipv6(), *ip));
    ips.dedup();
    ips.into_iter()
        .map(|ip| SocketAddr::new(ip, port).to_string())
        .collect()
}

// Jangan menahan aktor pada enumerasi antarmuka. Pekerja hanya menyimpan
// token pendengar, bukan identitas atau soket. Token juga memagari balapan
// dengan penghentian dan pengikatan ulang ke port yang sama.
pub(super) fn watch(ev: EvTx, listener: Arc<AtomicBool>, port: u16, ipv6: bool) {
    let _ = spawn_named("tetituts-local-addrs", move || {
        #[cfg(any(target_os = "linux", windows))]
        let mut notifier = if_addrs::IfChangeNotifier::new().ok();
        let mut previous = None;
        while !listener.load(Ordering::Acquire) {
            let preferred = preferred_sources();
            let addresses = match if_addrs::get_if_addrs() {
                Ok(all) => Some(candidates(
                    all.iter().filter(|i| i.is_oper_up()).map(|i| i.ip()),
                    &preferred,
                    port,
                    ipv6,
                )),
                // Kesalahan sementara tidak menghapus hasil yang masih ada.
                Err(_) if previous.is_some() => None,
                Err(_) => Some(candidates(
                    preferred.iter().copied(),
                    &preferred,
                    port,
                    ipv6,
                )),
            };
            if let Some(addresses) = addresses {
                if previous.as_ref() != Some(&addresses) {
                    previous = Some(addresses.clone());
                    ev.net_until_stopped(
                        NetEvent::LocalAddresses {
                            listener: listener.clone(),
                            addresses,
                        },
                        &listener,
                    );
                }
            }
            // Sebagian OS hanya memberi tahu perubahan carrier, bukan DHCP.
            // Tetap periksa berkala dan jangan biarkan shutdown menunggu.
            let interval = if previous.as_ref().is_some_and(Vec::is_empty) {
                1
            } else {
                5
            };
            let tick = Duration::from_secs(1);
            for _ in 0..interval {
                if listener.load(Ordering::Acquire) {
                    return;
                }
                #[cfg(any(target_os = "linux", windows))]
                if let Some(n) = notifier.as_mut() {
                    match n.wait(Some(tick)) {
                        Ok(_) => break,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                        Err(_) => notifier = None,
                    }
                }
                thread::sleep(tick);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_lan_without_gateway_has_copyable_addresses_only() {
        let ips = [
            "0.0.0.0",
            "127.0.0.1",
            "255.255.255.255",
            "224.0.0.1",
            "::",
            "::1",
            "ff02::fb",
            "100.96.2.3",
            "fd7a:115c:a1e0::7",
            "fe80::52",
            "169.254.3.5",
            "192.168.0.4",
            "::ffff:192.168.0.4",
            "fd02::4",
        ]
        .map(|ip| ip.parse().unwrap());
        assert_eq!(
            candidates(ips, &[], 4930, true),
            ["169.254.3.5:4930", "192.168.0.4:4930", "[fd02::4]:4930"]
        );
        let preferred = ["192.168.0.4", "10.7.1.3"].map(|ip| ip.parse().unwrap());
        assert_eq!(
            candidates(ips, &preferred, 9234, false),
            ["192.168.0.4:9234", "169.254.3.5:9234"]
        );
    }
}
