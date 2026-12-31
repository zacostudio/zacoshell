# 설치 파일

[English](installer.md) | **한국어** | [日本語](installer.ja.md)

zacosh를 다른 Windows 컴퓨터에 설치하는 파일을 만들고 쓰는 방법, 그리고 설치가 컴퓨터의 어디를 건드리는지 적는다.

## 만들기

```console
cargo installer
```

`cargo dist`가 하는 일을 하고(`build/zacosh.exe`, `build/bin/`), 설치 파일 `build/zacosh-<판>-setup.exe`를 만든다. 이 파일 하나만 옮기면 된다. 크기는 `zacosh.exe`와 같다(5MB쯤).

설치 파일은 `zacosh.exe`를 이름만 바꿔 복사한 것이다. `zacosh.exe`는 자기 이름에 `setup`이 들어 있으면 쉘이 아니라 설치 프로그램으로 돈다. 설치할 것이 `zacosh.exe` 하나뿐이고(도구 이름들은 같은 파일의 하드 링크다) 그 일을 `zacosh.exe`가 스스로 할 수 있어서, 따로 묶거나 압축하는 도구가 필요 없다. 내려받을 때 이름이 `zacosh-0.1.0-setup (1).exe`처럼 바뀌어도 알아본다.

GitHub에서는 `v0.1.9` 같은 태그를 올리면 워크플로(`.github/workflows/release.yml`)가 같은 명령으로 설치 파일을 만들어 그 태그의 릴리스에 SHA-256 파일과 함께 붙인다. 태그와 `Cargo.toml`의 판이 다르면 실패한다. 빌드하기 전에 테스트를 돌리고, 하나라도 실패하면 릴리스를 만들지 않는다. `master`에 올라온 커밋과 풀 리퀘스트마다 서식·린트·테스트를 돌리는 워크플로(`.github/workflows/ci.yml`)도 있다. GitHub의 러너는 관리자 권한이라 쉘이 `root`로 시작하므로, 테스트는 그때 만든 보통 사용자로 돌린다(`.github/scripts/test-as-user.ps1`).

## 설치하기

설치 파일을 두 번 누르거나 터미널에서 실행한다. 관리자 권한은 필요 없다.

```
███████╗ █████╗  ██████╗ ██████╗ 
╚══███╔╝██╔══██╗██╔════╝██╔═══██╗
  ███╔╝ ███████║██║     ██║   ██║
 ███╔╝  ██╔══██║██║     ██║   ██║
███████╗██║  ██║╚██████╗╚██████╔╝
╚══════╝╚═╝  ╚═╝ ╚═════╝ ╚═════╝ 
Shell v0.1.24 · setup

  Install to:        C:\Users\이름\AppData\Local\Programs\zacosh
  Add to user PATH:  yes
  Windows Terminal:  add a "ZacoShell" profile
  Start menu:        add a shortcut

Press Enter to install, or type n to cancel:
```

이미 설치되어 있으면 묻지 않고 업데이트만 한다: 설치된 폴더의 파일을 새 판으로 바꾸고 적어 둔 판 번호를 고친다. `PATH`, Windows Terminal 프로필, 시작 메뉴 바로 가기는 처음 설치할 때 정한 대로 둔다. 루트 폴더(`%LOCALAPPDATA%\zacosh`)의 계정, 암호, 설치한 패키지도 그대로다. 다른 폴더에 새로 설치하려면 `--dir 폴더`를 준다.

Enter를 누르면 설치한다. 끝나면 새 터미널에서 `zacosh`라고 치거나, Windows Terminal의 프로필 목록 또는 시작 메뉴에서 ZacoShell을 고른다.

| 옵션 | 뜻 |
|---|---|
| `--dir 폴더` | 설치할 폴더 (기본: `%LOCALAPPDATA%\Programs\zacosh`) |
| `--no-path` | 사용자의 `PATH`에 더하지 않는다 |
| `--no-terminal` | Windows Terminal에 프로필을 더하지 않는다 |
| `--no-shortcut` | 시작 메뉴에 바로 가기를 만들지 않는다 |
| `--no-wait` | 돌고 있는 이전 판의 프로그램이 끝나기를 기다리지 않는다 |
| `-y`, `--yes` | 묻지 않고 설치한다 (스크립트에서 쓸 때) |
| `-h`, `--help` | 도움말 |

이미 가지고 있는 `zacosh.exe`로도 같은 일을 한다: `zacosh --install [옵션]`.

새 판의 설치 파일을 다시 실행하면 그 자리에 덮어 설치한다(올리기). 설치 폴더의 실행 파일로 돌고 있는 프로그램(열어 둔 쉘, 도구, 서비스)이 있으면 그 목록을 보여 주고 모두 끝날 때까지 기다린 다음에 파일을 바꾼다. 기다리는 동안 Enter를 누르면 그만 기다리고 진행하며, `--no-wait`이면 처음부터 기다리지 않는다. `--yes`로 돌려도 기다린다. Enter를 누를 사람이 없으면(표준 입력이 닫혀 있으면) 1분만 기다리고 진행하며, 스크립트에서 바로 진행하려면 `--no-wait`을 함께 준다. 설치 파일을 띄운 쉘과 그 쉘이 함께 띄운 것(`설치 | tee`)은 설치가 끝나야 끝날 수 있으므로 기다리지 않는다. 보는 것은 설치가 놓은 실행 파일(`zacosh.exe`와 `bin`의 것)로 도는 프로세스뿐이고, 다른 사용자의 프로세스는 보이지 않아 기다리지 않는다. 기다리지 않고 진행하면 쓰이고 있는 파일은 `zacosh.exe.old0`처럼 옆으로 비켜 두고 새 파일을 놓으며, 비켜 둔 파일은 다음 설치나 제거 때 지운다. 그때 돌고 있던 zacosh는 끝날 때까지 옛 판으로 돈다.

다른 폴더에 다시 설치하면 전에 설치한 폴더는 그대로 남는다(`PATH`에서는 뺀다). 그 폴더는 직접 지운다.

설치 파일은 시작할 때 돌고 있는 `sudo` 도우미를 끝낸다(도우미가 `zacosh.exe`를 붙잡고 있어 바꿀 수 없기 때문이다). 설치 뒤의 첫 `sudo`는 Windows의 승격 확인을 다시 거친다.

## 제거하기

```console
zacosh --uninstall
```

또는 Windows 설정의 "설치된 앱"에서 zacosh를 제거한다. `y`를 치면 지운다(`--yes`를 주면 묻지 않는다).

설치가 놓은 것만 지운다. 설치 폴더에 사용자가 둔 다른 파일이 있으면 그 파일과 폴더는 남는다. 쉘이 쓰는 사용자 자료(`%LOCALAPPDATA%\zacosh`: `dnf`로 설치한 Linux 패키지 등)도 남는다. 필요 없으면 직접 지운다.

`zacosh --uninstall`은 설치된 그 파일로 불렀을 때만 일한다. 빌드 폴더나 내려받은 폴더의 `zacosh.exe`로 부르면 "this copy is not the installed one"이라고 하고 아무것도 지우지 않는다.

## 설치가 건드리는 곳

모두 지금 사용자의 것이다. 컴퓨터 전체의 설정(`HKEY_LOCAL_MACHINE`, `Program Files`)은 건드리지 않는다.

| 곳 | 설치 | 제거 |
|---|---|---|
| `<설치 폴더>\zacosh.exe` | 설치 파일 자신을 복사 | 지움 (돌고 있는 자기 자신도) |
| `<설치 폴더>\bin\<도구>.exe` 66개 | `zacosh.exe`의 하드 링크(안 되는 디스크면 복사). 도구 64개와 `sh`, `bash` | 지움 |
| 레지스트리 `HKCU\Environment`의 `Path` | 끝에 설치 폴더를 더함. 이미 있으면 그대로. 값의 꼴(`REG_EXPAND_SZ`)과 다른 항목은 그대로 둠 | 설치 폴더만 뺌 |
| 레지스트리 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\zacosh` | "설치된 앱" 목록에 올림 (이름, 판, 폴더, 제거 명령) | 지움 |
| `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\zacosh\zacosh.json` | Windows Terminal 프로필 조각. 사용자의 `settings.json`은 건드리지 않음 | 지움 |
| `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\zacosh\zacosh.ico` | Windows Terminal 프로필의 아이콘. 프로필 조각 옆에 쓴다 | 지움 |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\ZacoShell.lnk` | 바로 가기 | 지움 |

`bin` 폴더는 `PATH`에 넣지 않는다. 거기의 `find.exe`, `sort.exe`가 Windows의 같은 이름 명령을 가리게 되기 때문이다. zacosh는 시작할 때 자기가 띄우는 프로그램들에게만 그 폴더를 `PATH` 앞에 넣어 준다.

`PATH`를 바꾸면 열려 있는 프로그램들에게 알린다(`WM_SETTINGCHANGE`). 탐색기는 이것을 듣고 그 뒤에 띄우는 터미널에 새 `PATH`를 준다. 이미 열려 있는 터미널은 다시 열어야 한다.

## 만든 방식

- 소스는 `crates/zacosh-setup`에 있다. `domain`(옵션, `PATH` 고치기, 바로 가기 파일, 터미널 조각), `application`(설치, 제거), `infrastructure`(파일과 레지스트리).
- 바로 가기(`.lnk`)는 공개된 형식(MS-SHLLINK)대로 직접 만든다: 머리, 셸 항목 목록, 가리키는 곳, 글들, 환경 변수 경로 덩이. 한글이 든 경로로도 탐색기가 대상을 읽고 실행하는 것을 확인했다.
- 돌고 있는 실행 파일은 그냥은 지워지지 않는다. 파일의 내용을 다른 이름의 스트림으로 옮긴 뒤 "닫을 때 지움"을 걸면 이름이 곧 사라지고 프로세스는 끝까지 돈다(`zacosh_win32::io::delete_running`).
- 아이콘은 `crates/zacosh/zacosh.ico`다(어두운 터미널 바탕에 초록색 Z와 흰 커서. 16~64픽셀 일곱 크기와 256픽셀). `zacosh.exe`에 들어가므로 설치 파일, 설치된 `zacosh.exe`, 시작 메뉴의 바로 가기, "설치된 앱" 목록이 모두 같은 아이콘을 보인다. 빌드 스크립트(`crates/zacosh/build.rs`)가 아이콘 파일을 리소스 파일(`.res`)로 바꿔 링커에 넘기므로 리소스 컴파일러(`rc.exe`)는 필요 없다. 그림을 고치려면 `xtask/icon.py`를 고치고 `python xtask/icon.py`로 다시 만든다(표준 라이브러리만 쓴다. 빌드할 때는 돌지 않는다).
- 서명은 하지 않는다. 인터넷에서 내려받은 설치 파일을 두 번 누르면 Windows가 "알 수 없는 게시자" 경고(SmartScreen)를 보일 수 있다. 코드 서명 인증서가 있어야 없앨 수 있다.

## 확인한 것

`crates/zacosh/tests/setup.rs`가 설치 파일을 실제로 돌린다. 폴더와 레지스트리는 시험용 위치로 돌려서(`LOCALAPPDATA`, `APPDATA`, `ZACOSH_SETUP_REGISTRY`) 사용자의 진짜 설정은 건드리지 않는다.

- 물어볼 사람이 없으면 `--yes` 없이는 아무것도 하지 않는다.
- 설치 뒤: 파일, 도구 이름들, `Path`(있던 항목 뒤에 더해짐), 제거 정보, 터미널 조각, 바로 가기. 설치된 것이 쉘로도 도구(`basename.exe`)로도 돈다.
- 다시 설치해도 `Path`에 두 번 들어가지 않는다.
- 설치된 것이 아닌 복사본의 `--uninstall`은 거절한다.
- 제거 뒤: 설치가 놓은 것이 모두 없고, 사용자가 둔 파일과 `Path`의 다른 항목은 그대로다.
- 한글과 공백이 든 폴더(`--dir`)에 설치하고 제거한다.

손으로 확인한 것: zacosh와 도구가 돌고 있는 동안 덮어 설치하기, 바로 가기를 셸로 실행하기(한글 경로 포함).

진짜 사용자 설정에서 확인한 것 (2026-12-28, 이 컴퓨터에 설치했다가 제거):

- "설치된 앱" 정보(이름, 판, 크기, 제거 명령)가 등록되고, 시작 메뉴의 앱 목록(`Get-StartApps`)에 ZacoShell이 나온다.
- 사용자 `PATH`에 폴더가 들어가고, 새 `PATH`로 `zacosh.exe`를 찾아 실행한다.
- Windows Terminal이 조각 파일을 읽는다: `wt -p ZacoShell`이 설치된 `zacosh.exe`를 띄웠다.
- 제거 뒤 사용자 `PATH`가 설치 전과 한 글자도 다르지 않고, 설치 폴더, 바로 가기, 조각 파일, 등록 정보가 없다.

제거해도 남는 것 하나: Windows Terminal은 조각에서 읽은 프로필을 자기 `settings.json`에 한 줄(프로필 번호와 `"source"`)로 적어 둔다. 이것은 Windows Terminal이 적은 것이라 제거가 건드리지 않는다. 조각 파일이 없으면 그 프로필은 목록에 보이지 않는다.

프로필 번호는 조각 폴더의 이름(`zacosh`)과 짝이다. Windows Terminal은 한 번 본 번호를 `state.json`에 기억하고, 그 번호의 줄이 `settings.json`에 다른 `"source"`로 남아 있으면 새 프로필을 목록에 올리지 않는다. 그래서 옛 이름(`zbsh`)으로 설치한 적이 있는 컴퓨터에서는 0.1.4까지의 프로필이 보이지 않았다. 0.1.5부터 번호를 새로 주었다(`{a1d78ced-4879-4313-838b-39778bec828d}`). 조각 폴더의 이름을 바꾸게 되면 번호도 함께 바꾼다.
