//! 시작 메뉴에 놓는 바로 가기(`.lnk`) 파일을 만든다.
//!
//! 꼴은 Microsoft가 공개한 Shell Link 형식(MS-SHLLINK)이다.
//! 꼴은 차례로: 머리 76바이트, 셸 항목 목록(IDList: 내 PC → 드라이브 → 폴더들 → 파일), 가리키는 곳
//! (LinkInfo), 글들(설명, 시작 폴더), 덧붙이는 덩이(환경 변수로 적은 경로).
//!
//! 셸 항목 목록은 `C:\폴더\파일` 꼴의 경로에만 넣는다. 탐색기는 그것으로 아이콘과 속성을 보여 주고, 없으면
//! 나머지에 적힌 경로로 찾아 실행한다.

const HAS_ITEM_LIST: u32 = 0x0001;
const HAS_LINK_INFO: u32 = 0x0002;
const HAS_NAME: u32 = 0x0004;
const HAS_WORKING_DIRECTORY: u32 = 0x0010;
const IS_UNICODE: u32 = 0x0080;
const HAS_EXPANDABLE_TARGET: u32 = 0x0200;

/// 덧붙이는 덩이에 들어가는 경로의 최대 길이 (끝의 NUL 포함).
const PATH_SPAN: usize = 260;

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// 유니코드가 아닌 자리에 적는 경로. 읽는 쪽은 유니코드로 적은 것을 먼저 보므로, 옮길 수 없는 글자는
/// `?`로 둔다.
fn narrow(text: &str) -> Vec<u8> {
    text.chars()
        .map(|character| {
            if character.is_ascii() {
                character as u8
            } else {
                b'?'
            }
        })
        .collect()
}

/// 글 하나: 글자 수(UTF-16 단위)와 글.
fn counted(out: &mut Vec<u8>, text: &str) {
    let units = text.encode_utf16().count().min(usize::from(u16::MAX));
    out.extend_from_slice(&(units as u16).to_le_bytes());
    out.extend_from_slice(&wide(text)[..units * 2]);
}

/// 셸 항목 하나를 목록에 더한다: 크기(자신 포함)와 내용.
fn item(list: &mut Vec<u8>, content: &[u8]) -> Option<()> {
    let size = u16::try_from(content.len() + 2).ok()?;
    list.extend_from_slice(&size.to_le_bytes());
    list.extend_from_slice(content);
    Some(())
}

/// 폴더나 파일 하나를 가리키는 셸 항목의 내용.
fn file_item(name: &str, folder: bool) -> Vec<u8> {
    let mut out = Vec::new();
    // 종류(폴더 0x31, 파일 0x32), 빈 자리, 크기와 고친 시각(모름), 속성.
    out.push(if folder { 0x31 } else { 0x32 });
    out.push(0);
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&(if folder { 0x10u16 } else { 0x20 }).to_le_bytes());
    // 짧은 이름. 진짜 이름은 뒤의 덩이에 유니코드로 적는다.
    out.extend_from_slice(&narrow(name));
    out.push(0);
    // 덩이는 짝수 자리에서 시작한다 (항목의 처음부터 세어. 크기 2바이트가 앞에 있다).
    if out.len() % 2 != 0 {
        out.push(0);
    }
    let block_at = (out.len() + 2) as u16;
    let long = wide(name);
    // 긴 이름 덩이(BEEF0004, 3판): 크기, 판, 표지, 만든 시각과 읽은 시각(모름), 이름의 자리, 빈 자리,
    // 이름, 이 덩이의 자리.
    let block_size = (20 + long.len() + 2 + 2) as u16;
    out.extend_from_slice(&block_size.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&0xBEEF_0004u32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&0x14u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&long);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&block_at.to_le_bytes());
    out
}

/// `C:\폴더\…\파일` 꼴의 경로를 셸 항목 목록으로 바꾼다. 그런 꼴이 아니면 `None`이다.
fn item_list(target: &str) -> Option<Vec<u8>> {
    let bytes = target.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return None;
    }
    let parts: Vec<&str> = target[3..].split('\\').collect();
    if parts.iter().any(|part| part.is_empty() || part.len() > 255) {
        return None;
    }
    let mut list = Vec::new();
    // 내 PC ({20D04FE0-3AEA-1069-A2D8-08002B30309D}).
    item(
        &mut list,
        &[
            0x1F, 0x50, 0xE0, 0x4F, 0xD0, 0x20, 0xEA, 0x3A, 0x69, 0x10, 0xA2, 0xD8, 0x08, 0x00,
            0x2B, 0x30, 0x30, 0x9D,
        ],
    )?;
    // 드라이브: 종류와 `C:\`, 나머지는 빈 자리.
    let mut drive = vec![0x2F, bytes[0].to_ascii_uppercase(), b':', b'\\'];
    drive.resize(23, 0);
    item(&mut list, &drive)?;
    for (index, part) in parts.iter().enumerate() {
        item(&mut list, &file_item(part, index + 1 < parts.len()))?;
    }
    // 목록의 끝.
    list.extend_from_slice(&[0, 0]);
    let size = u16::try_from(list.len()).ok()?;
    let mut out = size.to_le_bytes().to_vec();
    out.extend_from_slice(&list);
    Some(out)
}

/// 가리키는 곳: 이 컴퓨터의 디스크에 있는 파일 하나.
fn link_info(target: &str) -> Vec<u8> {
    const HEADER: u32 = 0x24;
    // 볼륨: 크기, 고정 디스크(3), 일련번호(모름), 이름의 자리, 빈 이름.
    let mut volume = Vec::new();
    for value in [0x11u32, 3, 0, 0x10] {
        volume.extend_from_slice(&value.to_le_bytes());
    }
    volume.push(0);
    let mut path = narrow(target);
    path.push(0);
    let suffix = [0u8];
    let mut wide_path = wide(target);
    wide_path.extend_from_slice(&[0, 0]);
    let wide_suffix = [0u8, 0];

    let volume_at = HEADER;
    let path_at = volume_at + volume.len() as u32;
    let suffix_at = path_at + path.len() as u32;
    let wide_path_at = suffix_at + suffix.len() as u32;
    let wide_suffix_at = wide_path_at + wide_path.len() as u32;
    let size = wide_suffix_at + wide_suffix.len() as u32;

    let mut out = Vec::new();
    // 크기, 머리의 크기, "볼륨과 경로가 있다", 볼륨, 경로, 네트워크(없음), 나머지 경로, 유니코드로 적은 둘.
    for value in [
        size,
        HEADER,
        1,
        volume_at,
        path_at,
        0,
        suffix_at,
        wide_path_at,
        wide_suffix_at,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&volume);
    out.extend_from_slice(&path);
    out.extend_from_slice(&suffix);
    out.extend_from_slice(&wide_path);
    out.extend_from_slice(&wide_suffix);
    out
}

/// 환경 변수를 풀어 쓰는 경로를 담는 덩이. 경로가 자리에 들어가지 않으면 `None`이다.
fn expandable_target(target: &str) -> Option<Vec<u8>> {
    let units = wide(target);
    if units.len() / 2 >= PATH_SPAN {
        return None;
    }
    let mut out = Vec::with_capacity(0x314);
    out.extend_from_slice(&0x314u32.to_le_bytes());
    out.extend_from_slice(&0xA000_0001u32.to_le_bytes());
    let mut plain = narrow(target);
    plain.truncate(PATH_SPAN - 1);
    plain.resize(PATH_SPAN, 0);
    out.extend_from_slice(&plain);
    let mut units = units;
    units.resize(PATH_SPAN * 2, 0);
    out.extend_from_slice(&units);
    Some(out)
}

/// `target`(실행 파일의 온전한 경로)을 띄우는 바로 가기 파일의 내용.
///
/// `directory`는 시작할 폴더이고 `%USERPROFILE%`처럼 적어도 된다. `description`은 마우스를 올렸을 때
/// 보이는 설명이다.
pub fn link(target: &str, directory: &str, description: &str) -> Vec<u8> {
    let extra = expandable_target(target);
    let items = item_list(target);
    let mut flags = HAS_LINK_INFO | HAS_NAME | HAS_WORKING_DIRECTORY | IS_UNICODE;
    if extra.is_some() {
        flags |= HAS_EXPANDABLE_TARGET;
    }
    if items.is_some() {
        flags |= HAS_ITEM_LIST;
    }
    let mut out = Vec::new();
    // 머리: 크기와 이 형식의 번호(00021401-0000-0000-C000-000000000046).
    out.extend_from_slice(&0x4Cu32.to_le_bytes());
    out.extend_from_slice(&[
        0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x46,
    ]);
    out.extend_from_slice(&flags.to_le_bytes());
    // 보통 파일 (FILE_ATTRIBUTE_ARCHIVE).
    out.extend_from_slice(&0x20u32.to_le_bytes());
    // 만든 시각, 읽은 시각, 고친 시각: 모름.
    out.extend_from_slice(&[0; 24]);
    // 크기(모름), 아이콘의 번호(첫째).
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    // 보통 크기의 창으로 띄운다 (SW_SHOWNORMAL).
    out.extend_from_slice(&1u32.to_le_bytes());
    // 단축키 없음, 그리고 비워 두는 자리.
    out.extend_from_slice(&[0; 12]);
    debug_assert_eq!(out.len(), 0x4C);

    if let Some(items) = items {
        out.extend_from_slice(&items);
    }
    out.extend_from_slice(&link_info(target));
    counted(&mut out, description);
    counted(&mut out, directory);
    if let Some(extra) = extra {
        out.extend_from_slice(&extra);
    }
    // 덧붙이는 덩이가 끝났다는 표시.
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn the_parts_are_where_the_format_says() {
        let target = "C:\\Users\\한글\\zacosh.exe";
        let bytes = link(target, "%USERPROFILE%", "zacosh");
        assert_eq!(number(&bytes, 0), 0x4C);
        assert_eq!(number(&bytes, 20), 0x297);
        assert_eq!(number(&bytes, 60), 1);

        // 셸 항목 목록: 내 PC, 드라이브, 폴더 둘, 파일. 크기를 따라가면 끝 표시에 닿는다.
        let list = u16::from_le_bytes([bytes[0x4C], bytes[0x4D]]) as usize;
        let mut at = 0x4E;
        let mut kinds = Vec::new();
        loop {
            let size = u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
            if size == 0 {
                break;
            }
            kinds.push(bytes[at + 2]);
            if matches!(bytes[at + 2], 0x31 | 0x32) {
                // 항목의 마지막 두 바이트는 긴 이름 덩이의 자리이고, 거기에 표지가 있다.
                let block =
                    u16::from_le_bytes([bytes[at + size - 2], bytes[at + size - 1]]) as usize;
                assert_eq!(block % 2, 0);
                assert_eq!(number(&bytes, at + block + 4), 0xBEEF_0004);
            }
            at += size;
        }
        assert_eq!(kinds, [0x1F, 0x2F, 0x31, 0x31, 0x32]);
        assert_eq!(at + 2, 0x4E + list);

        // 가리키는 곳: 적힌 크기만큼이고, 유니코드로 적은 경로가 그 안에 있다.
        let info = &bytes[0x4E + list..];
        let size = number(info, 0) as usize;
        assert_eq!(number(info, 4), 0x24);
        let wide_at = number(info, 28) as usize;
        let expected = wide(target);
        assert_eq!(&info[wide_at..wide_at + expected.len()], &expected[..]);
        assert_eq!(number(info, 32) as usize + 2, size);

        // 글 둘: 설명과 시작 폴더.
        let mut at = 0x4E + list + size;
        for text in ["zacosh", "%USERPROFILE%"] {
            let units = u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
            assert_eq!(units, text.encode_utf16().count());
            assert_eq!(&bytes[at + 2..at + 2 + units * 2], &wide(text)[..]);
            at += 2 + units * 2;
        }

        // 덧붙이는 덩이 하나와 끝 표시.
        assert_eq!(number(&bytes, at), 0x314);
        assert_eq!(number(&bytes, at + 4), 0xA000_0001);
        assert_eq!(bytes.len(), at + 0x314 + 4);
        assert_eq!(number(&bytes, at + 0x314), 0);
    }

    #[test]
    fn a_long_path_goes_without_the_extra_part() {
        let target = format!("C:\\{}\\zacosh.exe", "a".repeat(300));
        let bytes = link(&target, "", "");
        assert_eq!(
            number(&bytes, 20) & (HAS_EXPANDABLE_TARGET | HAS_ITEM_LIST),
            0
        );
        // 드라이브로 시작하지 않는 경로도 항목 목록 없이 간다.
        let bytes = link("\\\\server\\share\\zacosh.exe", "", "");
        assert_eq!(number(&bytes, 20) & HAS_ITEM_LIST, 0);
        assert_eq!(number(&bytes, bytes.len() - 4), 0);
    }
}
