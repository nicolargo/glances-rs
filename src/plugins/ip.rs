//! `ip` plugin — instantaneous, scalar. Payload: docs/api.md §5.16.
//!
//! **Private address** (always): the source address the kernel picks for
//! default-route traffic — a UDP `connect()` to a documentation address
//! sends no packet, it only resolves the route (Glances `get_ip_address`,
//! #3465) — with its netmask looked up on the owning interface. Without a
//! default route, the first non-loopback IPv4 interface address is used.
//! `gateway` is declared in the schema but never populated (Glances parity).
//!
//! **No public address.** Glances can query an external API for
//! `public_address`/`public_info_human`; glances-rs deliberately does not
//! (maintainer decision, 2026-12-13): no outbound call, no HTTP/TLS client in
//! the binary. Default refresh is 60 s (`PluginId::default_refresh`).

use super::{Clock, Plugin, PluginId, envelope};
use crate::config::Config;
use serde_json::{Map, Value, json};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::time::Duration;
use sysinfo::Networks;

pub struct IpPlugin {
    refresh: Duration,
}

impl IpPlugin {
    pub fn new(config: &Config) -> Self {
        Self {
            refresh: config.refresh_for(PluginId::Ip.as_str()),
        }
    }
}

/// Dotted IPv4 netmask for a prefix length (`24` -> `255.255.255.0`).
fn prefix_to_mask(prefix: u8) -> String {
    let bits = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix.min(32)))
    };
    Ipv4Addr::from(bits).to_string()
}

/// The routed source address for default-route IPv4 traffic, if any.
fn default_route_source() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((Ipv4Addr::new(192, 0, 2, 1), 53)).ok()?;
    match sock.local_addr().ok()?.ip() {
        // Hosts that blackhole bogons via lo can answer a loopback source.
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() => Some(v4),
        _ => None,
    }
}

/// `{address, mask, mask_cidr}` as Glances builds it (`null`/`0` when no
/// address or netmask is known).
fn private_ip() -> Map<String, Value> {
    let networks = Networks::new_with_refreshed_list();
    let v4_nets = || {
        networks.list().values().flat_map(|data| {
            data.ip_networks().iter().filter_map(|n| match n.addr {
                IpAddr::V4(a) => Some((a, n.prefix)),
                IpAddr::V6(_) => None,
            })
        })
    };
    let found = match default_route_source() {
        Some(addr) => Some((addr, v4_nets().find(|(a, _)| *a == addr).map(|(_, p)| p))),
        None => v4_nets()
            .find(|(a, _)| !a.is_loopback())
            .map(|(a, p)| (a, Some(p))),
    };
    let mut out = Map::new();
    let (address, prefix) = match found {
        Some((a, p)) => (Some(a.to_string()), p),
        None => (None, None),
    };
    out.insert("address".into(), json!(address));
    out.insert("mask".into(), json!(prefix.map(prefix_to_mask)));
    out.insert("mask_cidr".into(), json!(prefix.unwrap_or(0)));
    out
}

impl Plugin for IpPlugin {
    type State = Clock;

    fn id(&self) -> PluginId {
        PluginId::Ip
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    async fn collect(&self, clock: &mut Clock) -> Value {
        envelope(Value::Object(private_ip()), clock.tick())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_to_mask_matches_dotted_notation() {
        assert_eq!(prefix_to_mask(24), "255.255.255.0");
        assert_eq!(prefix_to_mask(16), "255.255.0.0");
        assert_eq!(prefix_to_mask(32), "255.255.255.255");
        assert_eq!(prefix_to_mask(0), "0.0.0.0");
        assert_eq!(prefix_to_mask(20), "255.255.240.0");
    }

    #[tokio::test]
    async fn collect_has_the_private_fields_and_no_public_ones() {
        let plugin = IpPlugin::new(&Config::default());
        let value = plugin.collect(&mut Clock::default()).await;
        let obj = value.as_object().unwrap();
        for f in [
            "address",
            "mask",
            "mask_cidr",
            "time_since_update",
            "_levels",
        ] {
            assert!(obj.contains_key(f), "missing {f}");
        }
        assert!(!obj.contains_key("public_address"));
        if let Some(addr) = obj["address"].as_str() {
            assert!(addr.parse::<Ipv4Addr>().is_ok(), "address = {addr}");
        }
    }

    #[test]
    fn default_refresh_is_sixty_seconds() {
        let plugin = IpPlugin::new(&Config::default());
        assert_eq!(plugin.refresh(), Duration::from_secs(60));
    }
}
