//! Reaching a host over TCP, trying IPv6 and IPv4 side by side.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::task::JoinSet;

use crate::error::plain;
use crate::{Error, Result};

/// How long all attempts together may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
/// Head start of one address before the next is tried too (RFC 8305).
const STAGGER: Duration = Duration::from_millis(250);

/// Connect to `host`. Cellular networks often have broken IPv6 or IPv4, so
/// the addresses race instead of waiting for each other's timeout.
pub(crate) async fn tcp(host: &str, port: u16) -> Result<TcpStream> {
    let work = async {
        let addrs: Vec<SocketAddr> =
            tokio::net::lookup_host((host, port)).await.map_err(|e| Error::Resolve { host: host.into(), why: plain(e) })?.collect();
        if addrs.is_empty() {
            return Err(Error::Resolve { host: host.into(), why: "it has no address".into() });
        }
        race(host, interleave(addrs)).await
    };
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, work).await.map_err(|_| Error::Timeout { host: host.into() })??;
    // Keystrokes are small packets: never hold them back.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

async fn race(host: &str, addrs: Vec<SocketAddr>) -> Result<TcpStream> {
    let mut tries = JoinSet::new();
    let mut addrs = addrs.into_iter();
    let mut last = String::new();
    loop {
        let next = addrs.next();
        let more = next.is_some();
        if let Some(addr) = next {
            tries.spawn(async move { TcpStream::connect(addr).await });
        }
        if tries.is_empty() {
            return Err(Error::Unreachable { host: host.into(), why: last });
        }
        // Until something connects, one try fails, or it's the next one's turn.
        let stagger = async { if more { tokio::time::sleep(STAGGER).await } else { std::future::pending().await } };
        tokio::select! {
            Some(done) = tries.join_next() => match done {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(e)) => last = plain(e),
                Err(e) => last = e.to_string(),
            },
            () = stagger => {}
        }
    }
}

/// The resolver's order, but alternating between IPv6 and IPv4.
fn interleave(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_v6 = addrs.first().is_some_and(SocketAddr::is_ipv6);
    let (a, b): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|x| x.is_ipv6() == first_v6);
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    let mut out = Vec::new();
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            return out;
        }
        out.extend(x);
        out.extend(y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_alternate() {
        let v = |s: &str| s.parse::<SocketAddr>().unwrap();
        let all = vec![v("[::1]:1"), v("[::2]:1"), v("1.1.1.1:1"), v("2.2.2.2:1"), v("3.3.3.3:1")];
        let order = interleave(all).iter().map(|a| a.is_ipv6()).collect::<Vec<_>>();
        assert_eq!(order, [true, false, true, false, false]);
    }

    #[test]
    fn falls_back_when_an_address_refuses() {
        crate::runtime().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let good = listener.local_addr().unwrap();
            let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
            assert_eq!(race("x", vec![gone, good]).await.unwrap().peer_addr().unwrap(), good);
            assert!(matches!(race("x", vec![gone]).await, Err(Error::Unreachable { .. })));
        });
    }
}
