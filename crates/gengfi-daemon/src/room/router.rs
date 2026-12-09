//! Lets friends in through the home router while a room is open: a UPnP port
//! mapping for IPv4 and, where the router filters IPv6, a firewall pinhole.
//! Best effort: many routers have UPnP off, and some connections share their
//! public address (then friends can't reach this PC at all).

use igd_next::{PortMappingProtocol, SearchOptions};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// How long the router keeps the opening if Geng-fi can't close it.
const LEASE_SECS: u32 = 6 * 3600;

#[derive(Debug)]
pub struct Mapping {
    gateway: igd_next::Gateway,
    port: u16,
    mapped: bool,
    /// Public IPv4 address, when the port mapping worked.
    pub external_v4: Option<IpAddr>,
    /// IPv6 firewall pinhole id, when one was opened.
    pub pinhole: Option<u16>,
}

/// Opens `port` towards this PC; `None` when no router answered.
pub fn open(port: u16, lan: Option<IpAddr>, global_v6: Option<IpAddr>) -> Option<Mapping> {
    let mut options = SearchOptions::default();
    options.timeout = Some(Duration::from_secs(3));
    options.single_search_timeout = Some(Duration::from_secs(2));
    let gateway = match igd_next::search_gateway(options) {
        Ok(g) => g,
        Err(e) => {
            tracing::info!("room: no UPnP router ({e})");
            return None;
        }
    };
    let mut m = Mapping { gateway, port, mapped: false, external_v4: None, pinhole: None };
    if let Some(ip @ IpAddr::V4(_)) = lan {
        match m.gateway.add_port(PortMappingProtocol::TCP, port, SocketAddr::new(ip, port), LEASE_SECS, "Geng-fi room")
        {
            Ok(()) => {
                m.mapped = true;
                m.external_v4 = m.gateway.get_external_ip().ok().filter(|ip| is_public_v4(ip));
            }
            Err(e) => tracing::info!("room: the router refused the port mapping ({e})"),
        }
    }
    if let Some(IpAddr::V6(v6)) = global_v6 {
        match m.gateway.add_pinhole(
            PortMappingProtocol::TCP,
            std::net::SocketAddrV6::new(v6, port, 0, 0),
            LEASE_SECS.min(86_400),
        ) {
            Ok(id) => m.pinhole = Some(id),
            Err(e) => tracing::debug!("room: no IPv6 pinhole ({e})"),
        }
    }
    Some(m)
}

/// Shared (carrier-grade NAT) and private addresses can't be reached from outside.
fn is_public_v4(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || (o[0] == 100 && (64..128).contains(&o[1])))
        }
        IpAddr::V6(_) => false,
    }
}

impl Mapping {
    pub fn close(self) {
        if self.mapped {
            let _ = self.gateway.remove_port(PortMappingProtocol::TCP, self.port);
        }
        if let Some(id) = self.pinhole {
            let _ = self.gateway.remove_pinhole(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_addresses_are_not_public() {
        assert!(is_public_v4(&"203.0.113.9".parse().unwrap()));
        assert!(!is_public_v4(&"192.168.1.20".parse().unwrap()));
        assert!(!is_public_v4(&"100.72.1.1".parse().unwrap()), "carrier-grade NAT");
    }
}
