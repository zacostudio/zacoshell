//! `zacosh.exe`에 응용 프로그램 매니페스트와 아이콘을 넣는다. 둘 다 링커가 직접 넣으므로 리소스
//! 컴파일러는 쓰지 않는다: 매니페스트는 링커 옵션으로, 아이콘은 여기서 만든 리소스 파일(`.res`)로 넘긴다.
//!
//! 설치 파일(`zacosh-판-setup.exe`)은 `zacosh.exe` 그대로이므로 같은 아이콘을 갖는다. 시작 메뉴의 바로
//! 가기와 "설치된 앱" 목록도 이 실행 파일의 첫 아이콘을 쓴다.

use std::env;
use std::fs;
use std::path::Path;

/// 리소스의 종류 (`RT_ICON`, `RT_GROUP_ICON`).
const ICON: u16 = 3;
const GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=zacosh.manifest");
    println!("cargo:rerun-if-changed=zacosh.ico");
    let Ok(directory) = env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    // MSVC 링커의 옵션이다. 이 프로젝트는 Windows의 MSVC 대상만 지원한다.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let manifest = Path::new(&directory).join("zacosh.manifest");
    println!("cargo:rustc-link-arg-bin=zacosh=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=zacosh=/MANIFESTINPUT:{}",
        manifest.display()
    );

    // 거의 쓰지 않는 DLL은 처음 쓸 때 올린다. 뜰 때마다 모두 올리면 스크립트 하나가 뜨는 시간의 5분의 1쯤이 든다.
    // 이렇게 올리는 것에는 위의 `/DEPENDENTLOADFLAG`가 듣지 않는다. `main`이 맨 먼저 `system_libraries_only`를 불러
    // Windows의 시스템 폴더에서만 찾게 한다.
    println!("cargo:rustc-link-arg-bin=zacosh=delayimp.lib");
    for library in [
        "advapi32", "combase", "iphlpapi", "ktmw32", "shell32", "user32", "winhttp", "ws2_32",
    ] {
        println!("cargo:rustc-link-arg-bin=zacosh=/DELAYLOAD:{library}.dll");
    }

    let icon = Path::new(&directory).join("zacosh.ico");
    let bytes = fs::read(&icon).unwrap_or_else(|e| panic!("{}: {e}", icon.display()));
    let resources =
        icon_resources(&bytes).unwrap_or_else(|| panic!("{}: not an icon file", icon.display()));
    let out = env::var("OUT_DIR").expect("cargo가 OUT_DIR을 정해 준다");
    let out = Path::new(&out).join("zacosh.res");
    fs::write(&out, resources).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    println!("cargo:rustc-link-arg-bin=zacosh={}", out.display());
}

/// 아이콘 파일(`.ico`)의 내용을 리소스 파일(`.res`)의 내용으로 바꾼다. 꼴이 맞지 않으면 `None`이다.
///
/// 아이콘 파일은 머리(6바이트)와 그림마다 16바이트의 목록, 그리고 그림들이다. 리소스로는 그림 하나하나가
/// `RT_ICON`(번호 1부터)이 되고, 목록은 그림의 자리 대신 그 번호를 적은 `RT_GROUP_ICON` 하나가 된다.
/// 탐색기는 이름이 가장 앞서는 `RT_GROUP_ICON`을 그 실행 파일의 아이콘으로 쓴다.
fn icon_resources(file: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
    if word(0)? != 0 || word(2)? != 1 {
        return None;
    }
    let count = word(4)?;
    if count == 0 {
        return None;
    }

    // 리소스 파일은 빈 항목 하나로 시작한다. 32비트 꼴이라는 표시다.
    let mut out = Vec::new();
    resource(&mut out, 0, 0, 0, &[]);

    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&count.to_le_bytes());
    for index in 0..count {
        let entry = 6 + 16 * usize::from(index);
        let size = long(entry + 8)? as usize;
        let at = long(entry + 12)? as usize;
        let image = file.get(at..at.checked_add(size)?)?;
        let id = index + 1;
        // 0x1010: 옮길 수 있고 버려도 되는 것 (리소스 컴파일러가 아이콘에 적는 값).
        resource(&mut out, ICON, id, 0x1010, image);
        // 너비, 높이, 색 수, 빈 자리, 판 수, 색의 비트 수, 크기까지는 그대로이고 자리 대신 번호가 온다.
        group.extend_from_slice(file.get(entry..entry + 12)?);
        group.extend_from_slice(&id.to_le_bytes());
    }
    // 0x1030: 위에 더해 "그대로 읽는 것".
    resource(&mut out, GROUP_ICON, 1, 0x1030, &group);
    Some(out)
}

/// 리소스 하나를 적는다: 머리(내용의 크기, 머리의 크기, 종류, 번호, …)와 내용. 4바이트 단위로 맞춘다.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, memory: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    // 종류와 번호. 앞의 0xFFFF는 이름이 아니라 숫자라는 뜻이다.
    for number in [kind, id] {
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
        out.extend_from_slice(&number.to_le_bytes());
    }
    // 데이터의 판(0), 메모리 표지, 언어(0x0409: 영어), 판(0), 특성(0).
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&memory.to_le_bytes());
    let language: u16 = if kind == 0 { 0 } else { 0x0409 };
    out.extend_from_slice(&language.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}
