//! netlink(`NETLINK_ROUTE`)로 묻는 네트워크 장치와 주소에 답을 짓는다.
//!
//! glibc의 `getifaddrs`와 `ip addr`가 이 길로 묻는다. 목록을 달라는 두 물음(`RTM_GETLINK`, `RTM_GETADDR`)에만
//! 답하고 나머지는 "할 수 없다"고 답한다.

use std::net::IpAddr;

use zacosh_kernel::domain::procfs::Interface;

const ERROR: u16 = 2;
const DONE: u16 = 3;
const NEW_LINK: u16 = 16;
const GET_LINK: u16 = 18;
const NEW_ADDRESS: u16 = 20;
const GET_ADDRESS: u16 = 22;
/// 깃발: 물음, 여러 조각 가운데 하나, 답을 달라, 목록을 달라.
const REQUEST: u16 = 0x1;
const MULTI: u16 = 0x2;
const ACK: u16 = 0x4;
const DUMP: u16 = 0x300;
const EOPNOTSUPP: i32 = 95;

/// 메시지 하나: 머리(길이, 종류, 깃발, 차례, 받는 이) 뒤에 `body`.
fn message(kind: u16, flags: u16, sequence: u32, port: u32, body: &[u8]) -> Vec<u8> {
    let mut bytes = ((16 + body.len()) as u32).to_le_bytes().to_vec();
    bytes.extend(kind.to_le_bytes());
    bytes.extend(flags.to_le_bytes());
    bytes.extend(sequence.to_le_bytes());
    bytes.extend(port.to_le_bytes());
    bytes.extend(body);
    bytes
}

/// 딸린 값 하나: 길이와 종류 뒤에 값, 그리고 4바이트 경계까지의 빈칸.
fn attribute(body: &mut Vec<u8>, kind: u16, value: &[u8]) {
    body.extend(((4 + value.len()) as u16).to_le_bytes());
    body.extend(kind.to_le_bytes());
    body.extend(value);
    body.resize(body.len().next_multiple_of(4), 0);
}

fn link(interface: &Interface) -> Vec<u8> {
    // ifinfomsg: 계열, 빈칸, 장치의 종류, 번호, 깃발, 바뀐 깃발.
    let mut body = vec![0, 0];
    body.extend(interface.kind().to_le_bytes());
    body.extend(interface.index.to_le_bytes());
    body.extend(interface.flags().to_le_bytes());
    body.extend(0u32.to_le_bytes());
    let mut name = interface.name.clone().into_bytes();
    name.push(0);
    attribute(&mut body, 3, &name);
    // 대기열 길이, 상태(모름 0, 내려감 2, 올라옴 6), MTU.
    attribute(&mut body, 13, &1000u32.to_le_bytes());
    let state = match (interface.loopback, interface.up) {
        (true, _) => 0u8,
        (false, true) => 6,
        (false, false) => 2,
    };
    attribute(&mut body, 16, &[state]);
    attribute(&mut body, 4, &interface.mtu.to_le_bytes());
    attribute(&mut body, 1, &interface.hardware);
    let broadcast = if interface.loopback {
        [0; 6]
    } else {
        [0xff; 6]
    };
    attribute(&mut body, 2, &broadcast);
    // 오간 양: 받은 패킷, 보낸 패킷, 받은 바이트, 보낸 바이트, 오류 둘, 버림 둘, 그리고 나머지 칸들.
    let (received, sent) = (&interface.received, &interface.sent);
    let counters = [
        received.packets,
        sent.packets,
        received.bytes,
        sent.bytes,
        received.errors,
        sent.errors,
        received.dropped,
        sent.dropped,
    ];
    let mut narrow = Vec::new();
    let mut wide = Vec::new();
    for index in 0..24 {
        let value = counters.get(index).copied().unwrap_or(0);
        narrow.extend((value as u32).to_le_bytes());
        wide.extend(value.to_le_bytes());
    }
    attribute(&mut body, 7, &narrow);
    attribute(&mut body, 23, &wide);
    body
}

fn address(interface: &Interface, ip: &IpAddr, prefix: u8) -> Vec<u8> {
    let (family, raw) = match ip {
        IpAddr::V4(ip) => (2u8, ip.octets().to_vec()),
        IpAddr::V6(ip) => (10u8, ip.octets().to_vec()),
    };
    // 닿는 범위: 이 컴퓨터 안(254), 이어진 선 안(253), 어디든(0).
    let scope = match ip {
        _ if ip.is_loopback() => 254,
        IpAddr::V6(ip) if ip.segments()[0] & 0xffc0 == 0xfe80 => 253,
        IpAddr::V4(ip) if ip.is_link_local() => 253,
        _ => 0u8,
    };
    // ifaddrmsg: 계열, 앞자리 길이, 깃발(바뀌지 않는 주소), 범위, 장치 번호.
    let mut body = vec![family, prefix, 0x80, scope];
    body.extend(interface.index.to_le_bytes());
    attribute(&mut body, 1, &raw);
    if let IpAddr::V4(ip) = ip {
        attribute(&mut body, 2, &raw);
        if !interface.loopback && prefix < 31 {
            let mask = u32::MAX.checked_shr(u32::from(prefix)).unwrap_or(0);
            attribute(&mut body, 4, &(u32::from(*ip) | mask).to_be_bytes());
        }
        let mut name = interface.name.clone().into_bytes();
        name.push(0);
        attribute(&mut body, 3, &name);
    }
    attribute(&mut body, 8, &0x80u32.to_le_bytes());
    body
}

/// 프로그램이 보낸 것(`request`)에 대한 답들. 하나하나가 한 번에 받는 덩어리다.
/// `interfaces`는 답을 지어야 할 때만 부른다. `port`는 물은 소켓의 번호다.
pub fn answer(
    request: &[u8],
    port: u32,
    interfaces: &mut dyn FnMut() -> Vec<Interface>,
) -> Vec<Vec<u8>> {
    let mut answers = Vec::new();
    let mut rest = request;
    while rest.len() >= 16 {
        let word =
            |at: usize| u32::from_le_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]]);
        let length = word(0) as usize;
        if length < 16 || length > rest.len() {
            break;
        }
        let kind = u16::from_le_bytes([rest[4], rest[5]]);
        let flags = u16::from_le_bytes([rest[6], rest[7]]);
        let sequence = word(8);
        let (head, body) = (&rest[..16], &rest[16..length]);
        rest = &rest[length.next_multiple_of(4).min(rest.len())..];
        if flags & REQUEST == 0 {
            continue;
        }
        let refuse = |code: i32| {
            let mut body = (-code).to_le_bytes().to_vec();
            body.extend(head);
            message(ERROR, 0, sequence, port, &body)
        };
        match kind {
            GET_LINK | GET_ADDRESS if flags & DUMP == DUMP => {
                // 물음의 첫 바이트는 보고 싶은 주소의 계열이다 (0이면 모두).
                let family = body.first().copied().unwrap_or(0);
                for interface in interfaces() {
                    if kind == GET_LINK {
                        answers.push(message(NEW_LINK, MULTI, sequence, port, &link(&interface)));
                        continue;
                    }
                    for (ip, prefix) in &interface.addresses {
                        let wanted = match ip {
                            IpAddr::V4(_) => family == 0 || family == 2,
                            IpAddr::V6(_) => family == 0 || family == 10,
                        };
                        if wanted {
                            let body = address(&interface, ip, *prefix);
                            answers.push(message(NEW_ADDRESS, MULTI, sequence, port, &body));
                        }
                    }
                }
                answers.push(message(DONE, MULTI, sequence, port, &[0; 4]));
            }
            // 아무 일도 하지 않는 메시지에는 답을 달라고 했을 때만 "됐다"고 답한다.
            1 => {
                if flags & ACK != 0 {
                    answers.push(refuse(0));
                }
            }
            _ => answers.push(refuse(EOPNOTSUPP)),
        }
    }
    answers
}

#[cfg(test)]
mod tests {
    use super::*;
    use zacosh_kernel::domain::procfs::Traffic;

    fn interfaces() -> Vec<Interface> {
        vec![
            Interface {
                name: "lo".to_string(),
                index: 1,
                loopback: true,
                up: true,
                mtu: 65536,
                addresses: vec![
                    ("127.0.0.1".parse().unwrap(), 8),
                    ("::1".parse().unwrap(), 128),
                ],
                ..Interface::default()
            },
            Interface {
                name: "eth0".to_string(),
                index: 7,
                up: true,
                hardware: [0, 1, 2, 3, 4, 5],
                mtu: 1500,
                addresses: vec![("10.1.2.3".parse().unwrap(), 24)],
                received: Traffic {
                    bytes: 5_000_000_000,
                    packets: 9,
                    errors: 0,
                    dropped: 0,
                },
                ..Interface::default()
            },
        ]
    }

    fn ask(kind: u16, flags: u16, family: u8) -> Vec<Vec<u8>> {
        let request = message(kind, flags, 77, 0, &[family, 0, 0, 0]);
        answer(&request, 4321, &mut interfaces)
    }

    /// 메시지의 종류, 차례, 받는 이, 그리고 몸.
    fn parts(bytes: &[u8]) -> (u16, u32, u32, &[u8]) {
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize,
            bytes.len()
        );
        (
            u16::from_le_bytes([bytes[4], bytes[5]]),
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
            &bytes[16..],
        )
    }

    /// 몸에서 `skip`바이트 뒤의 딸린 값들.
    fn attributes(body: &[u8], skip: usize) -> Vec<(u16, Vec<u8>)> {
        let (mut found, mut rest) = (Vec::new(), &body[skip..]);
        while rest.len() >= 4 {
            let length = u16::from_le_bytes([rest[0], rest[1]]) as usize;
            found.push((
                u16::from_le_bytes([rest[2], rest[3]]),
                rest[4..length].to_vec(),
            ));
            rest = &rest[length.next_multiple_of(4)..];
        }
        found
    }

    #[test]
    fn every_device_is_listed_and_the_list_ends() {
        let answers = ask(GET_LINK, REQUEST | DUMP, 0);
        assert_eq!(answers.len(), 3);
        let (kind, sequence, port, body) = parts(&answers[1]);
        assert_eq!((kind, sequence, port), (NEW_LINK, 77, 4321));
        assert_eq!(&body[2..8], [1, 0, 7, 0, 0, 0]);
        let values = attributes(body, 16);
        let value = |kind: u16| &values.iter().find(|(found, _)| *found == kind).unwrap().1;
        assert_eq!(value(3), b"eth0\0");
        assert_eq!(value(1), &[0, 1, 2, 3, 4, 5]);
        assert_eq!(value(4), &1500u32.to_le_bytes());
        // 좁은 칸에는 넘친 값이 잘려 들어가고, 넓은 칸에는 온전히 들어간다.
        assert_eq!(value(7).len(), 96);
        assert_eq!(value(23)[16..24], 5_000_000_000u64.to_le_bytes());
        assert_eq!(parts(&answers[2]).0, DONE);
    }

    #[test]
    fn addresses_are_listed_for_the_family_asked() {
        let answers = ask(GET_ADDRESS, REQUEST | DUMP, 0);
        assert_eq!(answers.len(), 4);
        let (kind, _, _, body) = parts(&answers[2]);
        assert_eq!(kind, NEW_ADDRESS);
        assert_eq!(&body[..8], [2, 24, 0x80, 0, 7, 0, 0, 0]);
        let values = attributes(body, 8);
        assert_eq!(values[0], (1, vec![10, 1, 2, 3]));
        assert!(values.contains(&(4, vec![10, 1, 2, 255])));
        assert!(values.contains(&(3, b"eth0\0".to_vec())));
        // 루프백 주소는 이 컴퓨터 안에서만 닿는다.
        assert_eq!(parts(&answers[0]).3[..4], [2, 8, 0x80, 254]);
        assert_eq!(ask(GET_ADDRESS, REQUEST | DUMP, 10).len(), 2);
    }

    #[test]
    fn other_requests_are_refused() {
        let answers = ask(26, REQUEST | DUMP, 0);
        assert_eq!(answers.len(), 1);
        let (kind, sequence, _, body) = parts(&answers[0]);
        assert_eq!((kind, sequence), (ERROR, 77));
        assert_eq!(body[..4], (-95i32).to_le_bytes());
        // 잘린 것과 물음이 아닌 것에는 답하지 않는다.
        assert!(answer(&[1, 2, 3], 1, &mut interfaces).is_empty());
        assert!(answer(&message(GET_LINK, 0, 1, 0, &[]), 1, &mut interfaces).is_empty());
    }
}
