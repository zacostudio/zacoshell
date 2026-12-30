# 변경 내역

ZacoShell이 릴리스마다 무엇이 달라졌는지 쉬운 말로 적는다. 새 것이 위에 있다.
다른 언어: [English](CHANGELOG.md), [日本語](CHANGELOG.ja.md).

## 0.1.17 (unreleased)

- 새 명령 `chsh`. `chsh -s /usr/bin/zsh`를 하면 다음부터 ZacoShell이 zsh(또는 고른 쉘)로 열린다.
- Oh My Zsh가 평소의 한 줄 명령으로 설치된다. (`umask g-w,o-w` 같은 글자 꼴의 `umask`가 된다.)

## 0.1.16 (2026-12-30)

- ZacoShell이 이미 깔린 PC에서 설치 파일을 실행하면 업데이트만 한다. 아무것도 묻지 않고, PATH와 Windows Terminal 프로필, 시작 메뉴 바로 가기는 그대로 둔다.
- 시스템 패키지를 업데이트한 뒤에도 `dnf install btop` 같은 EPEL 패키지 설치가 계속 된다.
- 계정과 암호가 더 안전해졌다. 그것을 담은 파일이 실수로 비워지는 일이 없다.

## 0.1.15 (2026-12-30)

- 설치하자마자 `sudo`를 쓸 수 있다. 전에는 "is not in the sudoers file"이라고 나오는 PC가 있었다.
- 새 옵션 `--no-logo`로 로고 없이 쉘을 띄운다. 자기 로고를 보여 주는 터미널 프로그램에서 쓴다.
- 암호 없이 root가 될 수 있던 길 여러 개를 막았다.

## 0.1.14 (2026-12-30)

- `sudo`를 써도 Windows의 권한 확인 창이 뜨지 않는다. Linux처럼 ZacoShell의 암호만 묻는다.
- 고침: 쉘을 켤 때 "cd: /home/이름: No such file or directory"가 나오던 PC가 있었다.
- 쉘을 켜면 로고와 판 번호, 시각을 보여 준다. `touch ~/.hushlogin`으로 끈다.
- `dnf install zsh`로 `zsh`를 깔아 쓸 수 있다.

## 0.1.12 (2026-12-30)

- 홈이 ZacoShell 안의 `/home/이름`이 되었고 `.bashrc`와 `.profile`이 준비된다. Windows 사용자 폴더가 지저분해지지 않는다.
- 창 크기를 바꾸면 Linux 프로그램이 따라온다. `btop`, `top`, `less`, `nano`, `vi`, `ip`, `free`, `vmstat`이 된다.
- `btop`에 네트워크가 나온다. `/proc`과 `/sys`를 Linux처럼 `cat`과 `ls`로 볼 수 있다.
- 256색과 트루 컬러가 되고, Windows Terminal에 ZacoShell 아이콘이 나온다.

## 0.1.10 (2026-12-30)

- 쉘에서 `cmd.exe` 명령을 실행할 때의 문제를 고쳤다.
- 릴리스마다 자동으로 테스트한 뒤에 공개한다.

## 0.1.9 (2026-12-30)

- 릴리스마다 설치 파일을 자동으로 만들어 올린다.

## 0.1.8 (2026-12-30)

- 첫 공개 릴리스. 라이선스는 AGPL-3.0-or-later다.
- 프로그램과 설치 파일에 아이콘이 생겼다.
