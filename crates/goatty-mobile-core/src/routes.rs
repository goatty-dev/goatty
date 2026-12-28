//! Which of a host's addresses worked the last time, per network. At home
//! the local one is right, elsewhere another: trying the right one first
//! saves its rivals' head start on every connect.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;

use goatty_ssh::Route;
use serde::{Deserialize, Serialize};

use crate::files;
use crate::hosts::Host;

/// Networks to remember. The one unused for longest goes first.
const MAX_NETWORKS: usize = 40;

#[derive(Default, Serialize, Deserialize)]
struct Network {
    used: u64,
    /// By host.
    good: BTreeMap<String, (String, u16)>,
}

pub struct Routes {
    path: PathBuf,
    networks: BTreeMap<String, Network>,
}

/// A name for the network the phone is on, from its own address there. No
/// names of Wi-Fi networks: reading those takes the location permission.
pub fn network_here() -> Option<String> {
    let own = |bind: &str, to: &str| {
        // Nothing is sent: this only asks which address would be used.
        let s = UdpSocket::bind(bind).ok()?;
        s.connect(to.parse::<SocketAddr>().ok()?).ok()?;
        Some(s.local_addr().ok()?.ip())
    };
    own("0.0.0.0:0", "192.0.2.1:9").or_else(|| own("[::]:0", "[2001:db8::1]:9")).map(network_of)
}

fn network_of(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            format!("{a}.{b}.{c}")
        }
        IpAddr::V6(ip) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}")
        }
    }
}

impl Routes {
    pub fn load(path: PathBuf) -> Self {
        Self { networks: files::load(&path), path }
    }

    /// The ways to `host`, the one to try first in front.
    pub fn of(&self, host: &Host, network: Option<&str>) -> Vec<Route> {
        let mut all = vec![Route { host: host.address.clone(), port: host.port }];
        all.extend(host.routes.iter().map(|r| Route { host: r.address.clone(), port: r.port }));
        let good = network.and_then(|n| self.networks.get(n)?.good.get(&host.id));
        if let Some(i) = good.and_then(|(h, p)| all.iter().position(|r| r.host.eq_ignore_ascii_case(h) && r.port == *p)) {
            let best = all.remove(i);
            all.insert(0, best);
        }
        all
    }

    /// `route` got through.
    pub fn worked(&mut self, host: &str, network: Option<&str>, route: &Route) {
        let Some(network) = network else { return };
        let now = (route.host.clone(), route.port);
        let n = self.networks.entry(network.to_string()).or_default();
        n.used = crate::now_unix();
        if n.good.insert(host.to_string(), now.clone()) == Some(now) {
            return;
        }
        while self.networks.len() > MAX_NETWORKS {
            let Some(oldest) = self.networks.iter().min_by_key(|(_, n)| n.used).map(|(k, _)| k.clone()) else { break };
            self.networks.remove(&oldest);
        }
        self.save();
    }

    pub fn forget(&mut self, host: &str) {
        self.networks.values_mut().for_each(|n| drop(n.good.remove(host)));
        self.networks.retain(|_, n| !n.good.is_empty());
        self.save();
    }

    fn save(&self) {
        if let Err(e) = files::save(&self.path, &self.networks) {
            log::warn!("saving the routes: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::Address;

    #[test]
    fn the_last_good_route_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routes.json");
        let mut host: Host = serde_json::from_str(r#"{"id":"1","address":"box.lan","user":"me"}"#).unwrap();
        host.routes = vec![Address { address: "box.example".into(), port: 2222 }];
        let order = |r: &Routes, network| r.of(&host, network).iter().map(|r| r.host.clone()).collect::<Vec<_>>();
        let mut routes = Routes::load(path.clone());
        assert_eq!(order(&routes, Some("10.0.0")), ["box.lan", "box.example"]);
        routes.worked("1", Some("10.0.0"), &Route { host: "box.example".into(), port: 2222 });
        let mut routes = Routes::load(path);
        assert_eq!(order(&routes, Some("10.0.0")), ["box.example", "box.lan"]);
        assert_eq!(order(&routes, Some("192.168.1")), ["box.lan", "box.example"]);
        assert_eq!(order(&routes, None), ["box.lan", "box.example"]);
        routes.forget("1");
        assert_eq!(order(&routes, Some("10.0.0")), ["box.lan", "box.example"]);
    }

    #[test]
    fn networks_have_names() {
        assert_eq!(network_of("192.168.178.21".parse().unwrap()), "192.168.178");
        assert_eq!(network_of("2003:e8:c719:b800::1".parse().unwrap()), "2003:e8:c719:b800");
    }
}
