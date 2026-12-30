//! 네트워크 장치들과 그리로 오간 양.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr;

use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetIfEntry2, IP_ADAPTER_ADDRESSES_LH,
    MIB_IF_ROW2,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6};

/// 네트워크 장치 하나 (Windows가 알려 주는 그대로).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub index: u32,
    /// 장치의 종류 (`IF_TYPE_*`): 이더넷 6, 루프백 24, 무선 71.
    pub kind: u32,
    pub up: bool,
    pub hardware: [u8; 6],
    pub mtu: u32,
    /// 빠르기 (초당 비트). 모르면 0이다.
    pub speed: u64,
    /// 주소와 앞자리 길이.
    pub addresses: Vec<(IpAddr, u8)>,
    /// 밖으로 나가는 길목 (기본 게이트웨이, IPv4). 없으면 `None`이다.
    pub gateway: Option<Ipv4Addr>,
    /// 받은 양과 보낸 양: (바이트, 패킷, 오류, 버림).
    pub received: [u64; 4],
    pub sent: [u64; 4],
}

/// 이 컴퓨터의 네트워크 장치들. 알아내지 못하면 비어 있다.
pub fn adapters() -> Vec<Adapter> {
    // 주소를 붙일 수 있는 장치만 받는다. 모두 달라고 하면 장치 하나에 얹힌 거름 드라이버들까지 따로 나온다.
    let flags = GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_INCLUDE_GATEWAYS;
    // 구조체의 정렬(8바이트)에 맞는 버퍼.
    let mut buffer: Vec<u64> = vec![0; 16 * 1024 / 8];
    for _ in 0..4 {
        let mut size = (buffer.len() * 8) as u32;
        // SAFETY: `buffer`는 `size`바이트만큼 쓸 수 있고 정렬이 맞으며 `size`는 쓰기 가능한 지역 변수다.
        let status = unsafe {
            GetAdaptersAddresses(0, flags, ptr::null(), buffer.as_mut_ptr().cast(), &mut size)
        };
        match status {
            0 => return read_adapters(buffer.as_ptr().cast()),
            // ERROR_BUFFER_OVERFLOW: 알려 준 크기로 다시 묻는다.
            111 => buffer = vec![0; size as usize / 8 + 1],
            _ => return Vec::new(),
        }
    }
    Vec::new()
}

/// `first`는 방금 성공한 `GetAdaptersAddresses`가 채운 버퍼의 첫머리여야 한다. 버퍼는 부르는 쪽이 쥐고 있다.
fn read_adapters(first: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Adapter> {
    let mut found = Vec::new();
    let mut next = first;
    // SAFETY: 목록의 포인터들은 Windows가 같은 버퍼 안을 가리키게 채웠고, 끝은 널이다. 읽기만 한다.
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.Next;
        let mut addresses = Vec::new();
        let mut unicast = adapter.FirstUnicastAddress;
        // SAFETY: 위와 같다.
        while let Some(address) = unsafe { unicast.as_ref() } {
            unicast = address.Next;
            let socket = address.Address.lpSockaddr;
            if socket.is_null() {
                continue;
            }
            // SAFETY: `lpSockaddr`은 `iSockaddrLength`바이트의 주소를 가리킨다. 종류를 보고 그 크기만 읽는다.
            let family = unsafe { (*socket).sa_family };
            let length = address.Address.iSockaddrLength as usize;
            let ip = if family == AF_INET && length >= size_of::<SOCKADDR_IN>() {
                // SAFETY: 종류와 길이를 확인했다. 정렬에 기대지 않고 읽는다.
                let v4 = unsafe { socket.cast::<SOCKADDR_IN>().read_unaligned() };
                // SAFETY: 공용체의 모든 꼴이 같은 네 바이트다.
                IpAddr::V4(Ipv4Addr::from(
                    unsafe { v4.sin_addr.S_un.S_addr }.to_ne_bytes(),
                ))
            } else if family == AF_INET6 && length >= size_of::<SOCKADDR_IN6>() {
                // SAFETY: 위와 같다.
                let v6 = unsafe { socket.cast::<SOCKADDR_IN6>().read_unaligned() };
                // SAFETY: 공용체의 모든 꼴이 같은 열여섯 바이트다.
                IpAddr::V6(Ipv6Addr::from(unsafe { v6.sin6_addr.u.Byte }))
            } else {
                continue;
            };
            addresses.push((ip, address.OnLinkPrefixLength));
        }
        let mut gateway = None;
        let mut next_gateway = adapter.FirstGatewayAddress;
        // SAFETY: 위와 같다.
        while let Some(found) = unsafe { next_gateway.as_ref() } {
            next_gateway = found.Next;
            let socket = found.Address.lpSockaddr;
            if gateway.is_some()
                || socket.is_null()
                || (found.Address.iSockaddrLength as usize) < size_of::<SOCKADDR_IN>()
            {
                continue;
            }
            // SAFETY: 널이 아니고 길이를 확인했다. 정렬에 기대지 않고 읽는다.
            let v4 = unsafe { socket.cast::<SOCKADDR_IN>().read_unaligned() };
            if v4.sin_family == AF_INET {
                // SAFETY: 공용체의 모든 꼴이 같은 네 바이트다.
                gateway = Some(Ipv4Addr::from(
                    unsafe { v4.sin_addr.S_un.S_addr }.to_ne_bytes(),
                ));
            }
        }
        // SAFETY: 공용체의 두 꼴 모두 정수이고, `IfIndex`는 구조체의 버전과 상관없이 있다.
        let mut index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
        if index == 0 {
            index = adapter.Ipv6IfIndex;
        }
        let mut hardware = [0u8; 6];
        if adapter.PhysicalAddressLength == 6 {
            hardware.copy_from_slice(&adapter.PhysicalAddress[..6]);
        }
        // SAFETY: MIB_IF_ROW2는 정수와 배열로만 이루어져 0으로 채운 값이 유효하다.
        let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
        row.InterfaceLuid = adapter.Luid;
        // SAFETY: `row`는 쓰기 가능한 지역 변수이고 찾을 장치(`InterfaceLuid`)를 적어 두었다. 실패하면 0으로 남는다.
        if unsafe { GetIfEntry2(&mut row) } != 0 {
            // SAFETY: 위와 같다.
            row = unsafe { std::mem::zeroed() };
        }
        found.push(Adapter {
            index,
            kind: adapter.IfType,
            // IfOperStatusUp
            up: adapter.OperStatus == 1,
            hardware,
            mtu: adapter.Mtu,
            speed: if adapter.ReceiveLinkSpeed == u64::MAX {
                0
            } else {
                adapter.ReceiveLinkSpeed
            },
            addresses,
            gateway,
            received: [
                row.InOctets,
                row.InUcastPkts.saturating_add(row.InNUcastPkts),
                row.InErrors,
                row.InDiscards,
            ],
            sent: [
                row.OutOctets,
                row.OutUcastPkts.saturating_add(row.OutNUcastPkts),
                row.OutErrors,
                row.OutDiscards,
            ],
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loopback_adapter_is_listed_with_its_address() {
        let all = adapters();
        let loopback = all
            .iter()
            .find(|adapter| adapter.kind == 24)
            .expect("a loopback adapter");
        assert!(loopback.up);
        assert!(
            loopback.addresses.iter().any(|(address, length)| *address
                == IpAddr::V4(Ipv4Addr::LOCALHOST)
                && *length == 8)
        );
        assert!(all.iter().all(|adapter| adapter.index != 0));
    }
}
