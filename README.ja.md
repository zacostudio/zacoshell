# ZacoShell — Windowsで使うbash

[English](README.md) | [한국어](README.ko.md) | **日本語**

ZacoShell（コマンド名`zacosh`）はWindowsで動くbash互換シェルである。実行ファイル`zacosh.exe`ひとつがシェルであり、Unixツール（`ls`、`grep`、`sed`、`awk`など）とLinuxプログラムを実行する変換器までその中に入っている。ほかのシェルやランタイム（WSL、Cygwin、MSYS）は呼び出さない。

目標は、ほかの場所で作ったシェルスクリプトを直さずにWindowsのターミナルで使うことである。

```console
$ zacosh
me@pc:~$ pwd
/home/me
me@pc:~$ ls -l /c/Windows | head -3
me@pc:~$ for f in *.log; do grep -c ERROR "$f"; done
me@pc:~$ dnf install python3        # Linuxパッケージをシェルの中にインストール
me@pc:~$ python3 -c 'import sys; print(sys.platform)'
linux
```

## できること

- **bashの文法と組み込みコマンド。** パイプライン、リダイレクト、`[[ ]]`、`(( ))`、配列と連想配列、パラメーター展開のすべて、プロセス置換、関数、`trap`、ジョブ制御、行編集と履歴、Tab補完。特に書いていないものはbash 5.3の動作に従う。
- **Linuxのように見えるパス。** ホームは`/home/ユーザー`(シェルのルートフォルダーの中にあり、Windowsのユーザーフォルダーは`/c/Users/ユーザー`である)、一時フォルダーは`/tmp`、ドライブは`/c` `/d`である。実際にはWindowsのフォルダーであり、Windowsプログラムを実行するときは引数のパスがWindowsの形に変えられて渡される。Windows自体は変えない。
- **入っているUnixツール。** `awk` `base64` `basename` `cat` `chgrp` `chmod` `chown` `chsh` `cmp` `comm` `cp` `cut` `date` `df` `diff` `dirname` `dnf` `du` `env` `expand` `expr` `find` `fold` `getent` `gpasswd` `grep` `groupadd` `groupdel` `groupmod` `groups` `head` `hostname` `id` `install` `join` `journalctl` `ln` `ls` `md5sum` `mkdir` `mkfifo` `mknod` `mktemp` `mv` `nl` `nohup` `nproc` `od` `passwd` `paste` `ps` `readlink` `realpath` `rev` `rm` `rmdir` `rpm` `sed` `seq` `service` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `shuf` `sleep` `sort` `split` `stat` `su` `sudo` `systemctl` `tac` `tail` `tee` `time` `timeout` `touch` `tr` `truncate` `uname` `uniq` `useradd` `userdel` `usermod` `visudo` `wc` `which` `whoami` `xargs` `yes` `yum`。オプションと出力はGNUのものと同じにしてある。すべて`zacosh.exe`の中にあり、`/usr/bin`のファイルとして見える。
- **ユーザーと権限。** Red Hat Enterprise Linux 9と同じく、シェルを使う人は一般ユーザーであり、システムフォルダーは`root`のものである。ファイルごとに所有者・グループ・権限があり（`chown`、`chgrp`、`chmod`）、アカウントは`/etc/passwd`・`group`・`shadow`に置く（`useradd`、`passwd`、`su`など）。`sudo`は独自のパスワードと`/etc/sudoers`を使う。Windowsの昇格確認はなく、`root`はシェルの中でだけ`root`である。
- **Linuxプログラムの実行。** `rpm`と`dnf`（`yum`）でRedHat系（RHEL 9、Rocky、Almaなど）のx86-64パッケージをシェルの中にインストールし、インストールしたELFプログラムを名前を打つだけで実行する。zacoshがプログラムをメモリーに読み込み、LinuxのシステムコールをWindowsの呼び出しに変える（macOSのRosetta 2に近い位置づけである）。スレッド、`fork`/`exec`、シグナル、パイプ、ソケット、`epoll`が使える。例: `python3`、GNU `coreutils`、`make`。

インストールしたパッケージはシェルのルートフォルダー（`%LOCALAPPDATA%\zacosh\root`、`ZACOSH_ROOT`で変えられる）の中にだけ置かれる。

## ビルド

Rust 1.101以上（edition 2024）とWindows 10/11 x64が必要である。

```console
cargo dist
```

結果は`build/`フォルダーにできる。

| ファイル | 内容 |
|---|---|
| `build/zacosh.exe` | シェル |
| `build/bin/` | ツールの名前（`ls.exe`など、`zacosh.exe`のハードリンク）と`sh.exe`、`bash.exe` |

`build`フォルダーを丸ごと好きな場所に移して使えばよい。

## インストーラー

```console
cargo installer
```

`build/zacosh-<バージョン>-setup.exe`ができる。このファイルひとつをほかのコンピューターに移して実行すると、現在のユーザーのフォルダー（`%LOCALAPPDATA%\Programs\zacosh`）にインストールし、`PATH`、Windows Terminalのプロファイル、スタートメニューのショートカットを追加する。管理者権限は要らない。アンインストールは`zacosh --uninstall`である。詳しくは[docs/installer.md](docs/installer.ja.md)にある。

## 使い方

```console
build\zacosh.exe                 対話型
build\zacosh.exe -l              ログインシェル (~/.bash_profileを読む)
build\zacosh.exe script.sh 引数   スクリプトの実行
build\zacosh.exe -c 'コマンド'
```

Windows Terminalのプロファイルにコマンドラインとして`C:\…\build\zacosh.exe -l`を入れると既定のシェルになる。

## 文書

| 文書 | 内容 |
|---|---|
| [docs/user-guide.md](docs/user-guide.ja.md) | できることと、Linuxのbashと違う点 |
| [docs/tool-differences.md](docs/tool-differences.ja.md) | ツールごとのGNUと違う点 |
| [docs/tool-audit.md](docs/tool-audit.ja.md) | ツールの性能とセキュリティを点検した結果 |
| [docs/installer.md](docs/installer.ja.md) | インストーラーの作り方、インストールとアンインストールが触れる場所 |
| [docs/linux-runtime.md](docs/linux-runtime.ja.md) | Linuxプログラムを実行する方式と限界 |
| [docs/implementation-plan.md](docs/implementation-plan.ja.md) | 設計と段階別の計画 |
| [docs/progress.md](docs/progress.ja.md) | 進行状況 |

## ソースの配置

Cargoワークスペースであり、クレートごとにDDDの層（`domain`、`application`、`infrastructure`、`interface`）に分ける。層の間の依存方向は`tests/architecture.rs`が検査する。

| クレート | 担当 |
|---|---|
| `zacosh-syntax` | シェル文法の字句解析と構文解析 |
| `zacosh-kernel` | 値、変数、パターン、正規表現、暦、仮想パスなどの共通ドメイン |
| `zacosh-execution` | 展開、実行、組み込みコマンド、ジョブ制御 |
| `zacosh-interactive` | 行編集、履歴、補完、プロンプト |
| `zacosh-tools` | Unixツールと`rpm`、`dnf` |
| `zacosh-linux` | Linuxプログラムの変換器 (ELFの読み込み、システムコール) |
| `zacosh-setup` | インストールとアンインストール (`zacosh-…-setup.exe`、`zacosh --uninstall`) |
| `zacosh-win32` | Win32 APIを呼び出す唯一の場所 (`unsafe`はここにだけある) |
| `zacosh` | 実行ファイル`zacosh.exe` |

外部クレートは`windows-sys`ひとつだけを使う。

## 検査

```console
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`tests/cases/`の下の`.spec`ファイルがシェルとツールの動作を事例として書いたものであり、`cargo test`がすべて実行する。

## 知っておくべき限界

- x86-64のWindowsでだけ動く。
- Linuxプログラムはx86-64のELFだけを実行する。スレッド、`fork`、ソケット、プロセス間で共有するメモリー（Pythonの`multiprocessing`）、ファイルロック（sqlite）が使える。Linux用の`gcc`と`make`をインストールしてソースからビルドできる（`./configure --build=x86_64-pc-linux-gnu`）。パッケージのインストールスクリプトはzacoshが実行する（Luaで書かれたものは飛ばす）。`dnf`はパッケージのGPG署名（RSA）とリポジトリ一覧のSHA-256を確認する。詳しくは[docs/linux-runtime.md](docs/linux-runtime.ja.md)にある。
- WindowsにないUnixのパーミッション、所有者、iノードは、決まった規則で作り出した値を見せる。

## ライセンス

Copyright (C) 2026 ZacoStudio

ZacoShellはフリーソフトウェアである。[GNU Affero General Public License](LICENSE)バージョン3、または（希望により）それ以降のバージョンの条件に従って再配布および改変できる（`AGPL-3.0-or-later`）。役に立つことを願って配布するが、**いかなる保証もない**。詳しくはライセンス本文にある。

ソースは<https://github.com/zacostudio/zacoshell>にある。一緒に入っている他者の著作物とそのライセンスは[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.ja.md)と`licenses/`に書いてある。
