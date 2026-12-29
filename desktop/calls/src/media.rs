//! Carrying one webview's WebRTC traffic to another computer's webview.
//!
//! Each side's webview is told that the other side lives at one port on this computer (the only
//! ICE candidate in the SDP it is handed). What it sends there goes to the other computer as
//! datagrams, and what arrives is handed to the webview from that same port. STUN, DTLS and SRTP
//! pass through untouched, so the media stays encrypted from webview to webview.
//!
//! The port is on 127.0.0.1: nothing else on the network can reach it, and a change of Wi-Fi does
//! not move it. WKWebView sends there both before and after it was allowed to use the camera.

use std::collections::VecDeque;

use std::net::{Ipv4Addr, SocketAddr, UdpSocket as StdSocket};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use cowork_core::Link;
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// The largest datagram we hand the link. It takes 1200 bytes, but some network paths drop
/// datagrams that large.
const MAX_DATAGRAM: usize = 1000;
/// A webview's packets go up to about 1200 bytes and a page cannot ask for smaller ones, so the
/// big ones travel as two halves: kind, packet number, which half.
const HEADER: usize = 4;
const WHOLE: u8 = 0;
const HALF: u8 = 1;
/// How many halves wait for their other half before the oldest is given up.
const WAITING: usize = 16;

/// The datagrams that carry `packet`; none for one larger than WebRTC ever makes.
fn datagrams(id: u16, packet: &[u8]) -> Vec<Vec<u8>> {
    if packet.len() < MAX_DATAGRAM {
        return vec![[&[WHOLE], packet].concat()];
    }
    if packet.len() > 2 * (MAX_DATAGRAM - HEADER) {
        return Vec::new();
    }
    let id = id.to_le_bytes();
    packet
        .chunks(packet.len().div_ceil(2))
        .enumerate()
        .map(|(index, half)| [&[HALF, id[0], id[1], index as u8], half].concat())
        .collect()
}

/// Puts the halves back together, whichever of the two comes first.
#[derive(Default)]
struct Halves(VecDeque<(u16, u8, Bytes)>);

impl Halves {
    /// The packet that `datagram` completes, if it completes one.
    fn take(&mut self, datagram: &Bytes) -> Option<Bytes> {
        match *datagram.first()? {
            WHOLE => Some(datagram.slice(1..)),
            HALF if datagram.len() > HEADER => {
                let id = u16::from_le_bytes([datagram[1], datagram[2]]);
                let (index, half) = (datagram[3], datagram.slice(HEADER..));
                let other = self.0.iter().position(|(i, x, _)| *i == id && *x != index);
                let Some(at) = other else {
                    if self.0.len() == WAITING {
                        self.0.pop_front();
                    }
                    self.0.push_back((id, index, half));
                    return None;
                };
                let (_, _, other) = self.0.remove(at)?;
                let pair = if index == 0 {
                    [half, other]
                } else {
                    [other, half]
                };
                Some(pair.concat().into())
            }
            _ => None,
        }
    }
}

pub struct Proxy {
    pub addr: SocketAddr,
    socket: Arc<UdpSocket>,
    webview: Arc<Mutex<Option<SocketAddr>>>,
    halves: Halves,
    reader: JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Proxy {
    pub fn open(peer: String, link: Arc<dyn Link>) -> std::io::Result<Self> {
        let std = StdSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        std.set_nonblocking(true)?;
        let socket = Arc::new(UdpSocket::from_std(std)?);
        let addr = socket.local_addr()?;
        let webview = Arc::new(Mutex::new(None));
        let reader = tokio::spawn(read(socket.clone(), webview.clone(), peer, link));
        Ok(Self {
            addr,
            socket,
            webview,
            halves: Halves::default(),
            reader,
        })
    }

    /// A datagram from the other computer, for this computer's webview.
    pub fn deliver(&mut self, data: &Bytes) {
        let Some(packet) = self.halves.take(data) else {
            return;
        };
        if let Some(to) = *self.webview.lock().unwrap() {
            // A full send buffer is a lost packet, which the webview's WebRTC expects.
            let _ = self.socket.try_send_to(&packet, to);
        }
    }
}

async fn read(
    socket: Arc<UdpSocket>,
    webview: Arc<Mutex<Option<SocketAddr>>>,
    peer: String,
    link: Arc<dyn Link>,
) {
    let mut buffer = vec![0; 4096];
    let mut id: u16 = 0;
    loop {
        let Ok((len, from)) = socket.recv_from(&mut buffer).await else {
            continue;
        };
        *webview.lock().unwrap() = Some(from);
        id = id.wrapping_add(1);
        for datagram in datagrams(id, &buffer[..len]) {
            let _ = link.send_datagram(&peer, &datagram);
        }
    }
}

/// The SDP without the addresses its writer listens on: they are no use to anybody else.
pub fn strip_candidates(sdp: &str) -> String {
    sdp.lines()
        .filter(|l| !l.starts_with("a=candidate:") && !l.starts_with("a=end-of-candidates"))
        .flat_map(|l| [l, "\r\n"])
        .collect()
}

/// The SDP naming `addr` as the one place the other side is found.
pub fn with_candidate(sdp: &str, addr: SocketAddr) -> String {
    let candidate = format!(
        "a=candidate:1 1 udp 2113937151 {} {} typ host\r\na=end-of-candidates\r\n",
        addr.ip(),
        addr.port()
    );
    let mut out = String::new();
    let mut media = false;
    for line in strip_candidates(sdp).lines() {
        if line.starts_with("m=") {
            if media {
                out.push_str(&candidate);
            }
            media = true;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    if media {
        out.push_str(&candidate);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_packets_travel_as_two_small_datagrams() {
        let mut halves = Halves::default();
        for len in [1, 999, 1000, 1200, 1992] {
            let packet: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let mut sent: Vec<Bytes> = datagrams(7, &packet).into_iter().map(Into::into).collect();
            assert!(sent.iter().all(|d| d.len() <= MAX_DATAGRAM), "{len}");
            // The second half may overtake the first.
            sent.reverse();
            let got: Vec<Bytes> = sent.iter().filter_map(|d| halves.take(d)).collect();
            assert_eq!(got, [Bytes::from(packet)], "{len}");
        }
        assert!(datagrams(8, &[0; 1993]).is_empty());
    }

    #[test]
    fn only_the_proxy_candidate_remains() {
        let sdp = "v=0\r\nm=audio 9 X 111\r\na=candidate:9 1 udp 1 192.168.1.2 5 typ host\r\n\
                   a=mid:0\r\nm=video 9 X 96\r\na=mid:1\r\n";
        let out = with_candidate(sdp, "10.0.0.1:4000".parse().unwrap());
        assert!(!out.contains("192.168.1.2"));
        assert_eq!(out.matches("10.0.0.1 4000 typ host").count(), 2);
        assert!(out.find("a=mid:0").unwrap() < out.find("10.0.0.1").unwrap());
    }
}
