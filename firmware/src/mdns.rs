use core::net::Ipv4Addr;

use embassy_net::{
    udp::{PacketMetadata, UdpSocket},
    Stack,
};
use embassy_time::{Duration, Timer};
use log::{info, warn};

use flickering_led_driver::config::LampConfig;

const MDNS_PORT: u16 = 5353;
const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const DNS_CLASS_IN: u16 = 0x0001;
const DNS_CLASS_CACHE_FLUSH: u16 = 0x8000;
const DNS_TYPE_A: u16 = 0x0001;
const DNS_TYPE_ANY: u16 = 0x00ff;
const DNS_TTL_SECS: u32 = 120;
const SOCKET_BUF_SIZE: usize = 256;
const QUERY_BUF_SIZE: usize = 512;
const RESP_BUF_SIZE: usize = 256;

pub async fn run(stack: Stack<'static>) -> ! {
    loop {
        stack.wait_config_up().await;

        if !stack.has_multicast_group(MDNS_GROUP) {
            if let Err(e) = stack.join_multicast_group(MDNS_GROUP) {
                warn!(
                    "mdns: failed to join multicast group {}: {:?}",
                    MDNS_GROUP, e
                );
                Timer::after(Duration::from_secs(1)).await;
                continue;
            }
        }

        let mut rx_meta = [PacketMetadata::EMPTY; 1];
        let mut tx_meta = [PacketMetadata::EMPTY; 1];
        let mut rx_buf = [0u8; SOCKET_BUF_SIZE];
        let mut tx_buf = [0u8; SOCKET_BUF_SIZE];
        let mut socket =
            UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);

        if let Err(e) = socket.bind((Ipv4Addr::UNSPECIFIED, MDNS_PORT)) {
            warn!("mdns: bind failed: {:?}", e);
            Timer::after(Duration::from_secs(1)).await;
            continue;
        }

        info!(
            "mdns: listening on {} and advertising .local hostnames",
            MDNS_PORT
        );

        let mut query = [0u8; QUERY_BUF_SIZE];
        let mut response = [0u8; RESP_BUF_SIZE];

        loop {
            let (len, remote) = match socket.recv_from(&mut query).await {
                Ok(v) => v,
                Err(e) => {
                    warn!("mdns: recv error: {:?}", e);
                    Timer::after(Duration::from_millis(100)).await;
                    continue;
                }
            };
            info!("mdns: query from {} ({} bytes)", remote, len);

            let cfg = super::get_current_config();
            let Some(ip) = stack.config_v4().map(|cfg| cfg.address.address()) else {
                continue;
            };
            let Some(resp_len) = build_response(&query[..len], &mut response, &cfg, ip) else {
                continue;
            };
            info!("mdns: answer {}.local -> {}", cfg.hostname_str(), ip);

            if let Err(e) = socket.send_to(&response[..resp_len], remote).await {
                warn!("mdns: send error: {:?}", e);
                continue;
            }
            if let Err(e) = socket
                .send_to(&response[..resp_len], (MDNS_GROUP, MDNS_PORT))
                .await
            {
                warn!("mdns: multicast send error: {:?}", e);
            }
        }
    }
}

fn build_response(
    query: &[u8],
    response: &mut [u8],
    cfg: &LampConfig,
    ip: Ipv4Addr,
) -> Option<usize> {
    if query.len() < 12 {
        return None;
    }
    if query[2] & 0x80 != 0 {
        return None;
    }

    let id = u16::from_be_bytes([query[0], query[1]]);
    let qdcount = u16::from_be_bytes([query[4], query[5]]) as usize;
    if qdcount == 0 {
        return None;
    }

    let hostname = cfg.hostname_str();
    let qname_labels = [hostname.as_bytes(), b"local".as_slice()];

    let mut off = 12usize;
    let mut matched_question_start = 0usize;
    let mut matched_question_end = 0usize;
    while off < query.len() && off + 4 <= query.len() {
        let name_start = off;
        let name_end = parse_name(query, off)?;
        if name_end + 4 > query.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([query[name_end], query[name_end + 1]]);
        let qclass = u16::from_be_bytes([query[name_end + 2], query[name_end + 3]]);
        off = name_end + 4;

        if matches_name(query, name_start, &qname_labels)
            && matches!(qtype, DNS_TYPE_A | DNS_TYPE_ANY)
            && (qclass & 0x7fff) == DNS_CLASS_IN
        {
            matched_question_start = name_start;
            matched_question_end = off;
            break;
        }
    }

    if matched_question_end == 0 {
        return None;
    }

    let mut p = 0usize;
    write_u16(response, &mut p, id)?;
    write_u16(response, &mut p, 0x8400)?;
    write_u16(response, &mut p, 1)?;
    write_u16(response, &mut p, 1)?;
    write_u16(response, &mut p, 0)?;
    write_u16(response, &mut p, 0)?;
    write_bytes(
        response,
        &mut p,
        &query[matched_question_start..matched_question_end],
    )?;
    write_u16(response, &mut p, 0xc00c)?;
    write_u16(response, &mut p, DNS_TYPE_A)?;
    write_u16(response, &mut p, DNS_CLASS_IN | DNS_CLASS_CACHE_FLUSH)?;
    write_u32(response, &mut p, DNS_TTL_SECS)?;
    write_u16(response, &mut p, 4)?;
    let octets = ip.octets();
    write_bytes(response, &mut p, &octets)?;
    Some(p)
}

fn parse_name(packet: &[u8], mut off: usize) -> Option<usize> {
    let mut jumped = false;
    let mut end = off;
    let mut hops = 0usize;
    loop {
        if off >= packet.len() {
            return None;
        }
        let len = packet[off];
        if len & 0xc0 == 0xc0 {
            if off + 1 >= packet.len() {
                return None;
            }
            if !jumped {
                end = off + 2;
            }
            let ptr = (((len & 0x3f) as usize) << 8) | packet[off + 1] as usize;
            off = ptr;
            jumped = true;
            hops += 1;
            if hops > 8 {
                return None;
            }
            continue;
        }
        off += 1;
        if len == 0 {
            if !jumped {
                end = off;
            }
            return Some(end);
        }
        let label_len = len as usize;
        if off + label_len > packet.len() {
            return None;
        }
        off += label_len;
        if !jumped {
            end = off;
        }
    }
}

fn matches_name(packet: &[u8], mut off: usize, expected: &[&[u8]]) -> bool {
    let mut idx = 0usize;
    let mut hops = 0usize;
    loop {
        if off >= packet.len() {
            return false;
        }
        let len = packet[off];
        if len & 0xc0 == 0xc0 {
            if off + 1 >= packet.len() {
                return false;
            }
            let ptr = (((len & 0x3f) as usize) << 8) | packet[off + 1] as usize;
            off = ptr;
            hops += 1;
            if hops > 8 {
                return false;
            }
            continue;
        }
        off += 1;
        if len == 0 {
            return idx == expected.len();
        }
        let label_len = len as usize;
        if idx >= expected.len() || off + label_len > packet.len() {
            return false;
        }
        let expected_label = expected[idx];
        if expected_label.len() != label_len {
            return false;
        }
        for i in 0..label_len {
            if ascii_lower(packet[off + i]) != ascii_lower(expected_label[i]) {
                return false;
            }
        }
        idx += 1;
        off += label_len;
    }
}

fn write_u16(buf: &mut [u8], p: &mut usize, v: u16) -> Option<()> {
    write_bytes(buf, p, &v.to_be_bytes())
}

fn write_u32(buf: &mut [u8], p: &mut usize, v: u32) -> Option<()> {
    write_bytes(buf, p, &v.to_be_bytes())
}

fn write_bytes(buf: &mut [u8], p: &mut usize, bytes: &[u8]) -> Option<()> {
    let end = *p + bytes.len();
    if end > buf.len() {
        return None;
    }
    buf[*p..end].copy_from_slice(bytes);
    *p = end;
    Some(())
}

#[inline]
fn ascii_lower(b: u8) -> u8 {
    if (b'A'..=b'Z').contains(&b) {
        b + 32
    } else {
        b
    }
}
