//! 通过 Transfer 的 UDP 广播协议发现同网段电脑。

use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{net::UdpSocket, time::timeout};
use uuid::Uuid;

const PORT: u16 = 47718;
const PROBE: &[u8] = b"JINCHUAN_DISCOVER_V1";

#[derive(Deserialize)]
struct Reply {
    version: u16,
    id: Uuid,
    name: String,
    port: u16,
}

#[derive(Serialize)]
pub struct Computer {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: u16,
}

pub async fn discover() -> std::io::Result<Vec<Computer>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.set_broadcast(true)?;
    let mut sent = Ok(0);
    for target in broadcast_addresses() {
        let result = socket.send_to(PROBE, (target, PORT)).await;
        if !matches!(sent, Ok(n) if n > 0) {
            sent = result;
        }
    }
    sent?;
    receive(&socket, Duration::from_millis(1400)).await
}

async fn receive(socket: &UdpSocket, duration: Duration) -> std::io::Result<Vec<Computer>> {
    let mut buffer = [0; 1024];
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    let received = timeout(duration, async {
        while result.len() < 64 {
            let (length, source) = socket.recv_from(&mut buffer).await?;
            let Ok(reply) = serde_json::from_slice::<Reply>(&buffer[..length]) else {
                continue;
            };
            let endpoint = SocketAddr::new(source.ip(), reply.port);
            if reply.version == 1
                && !reply.id.is_nil()
                && reply.port != 0
                && seen.insert((reply.id, endpoint))
            {
                result.push(Computer {
                    id: reply.id,
                    name: reply.name.chars().take(64).collect(),
                    host: source.ip().to_string(),
                    port: reply.port,
                });
            }
        }
        Ok::<(), std::io::Error>(())
    })
    .await;
    if let Ok(result) = received {
        result?;
    }
    Ok(result)
}

fn broadcast_addresses() -> HashSet<Ipv4Addr> {
    let mut addresses = HashSet::from([Ipv4Addr::BROADCAST]);
    #[cfg(target_os = "macos")]
    // 系统返回的链表与 sockaddr 在 freeifaddrs 之前有效。
    unsafe {
        let mut head = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) == 0 {
            let mut next = head;
            while let Some(interface) = next.as_ref() {
                next = interface.ifa_next;
                let flags = (libc::IFF_UP | libc::IFF_BROADCAST) as u32;
                if interface.ifa_flags & flags != flags {
                    continue;
                }
                if let Some(address) = interface.ifa_dstaddr.as_ref()
                    && address.sa_family as i32 == libc::AF_INET
                    && usize::from(address.sa_len) >= std::mem::size_of::<libc::sockaddr_in>()
                {
                    let ipv4 = &*interface.ifa_dstaddr.cast::<libc::sockaddr_in>();
                    addresses.insert(Ipv4Addr::from(ipv4.sin_addr.s_addr.to_ne_bytes()));
                }
            }
            libc::freeifaddrs(head);
        }
    }
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collects_unique_v1_replies_at_the_datagram_source() {
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let id = Uuid::new_v4();
        let target = receiver.local_addr().unwrap();
        for (version, port) in [(2, 55301), (1, 0), (1, 55222), (1, 55222)] {
            let payload = serde_json::json!({ "version": version, "id": id, "name": "电脑", "port": port, "host": "192.168.4.5" });
            sender
                .send_to(payload.to_string().as_bytes(), target)
                .await
                .unwrap();
        }
        let found = receive(&receiver, Duration::from_millis(100))
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, id);
        assert_eq!(found[0].host, "127.0.0.1");
        assert_eq!(found[0].port, 55222);
    }
}
