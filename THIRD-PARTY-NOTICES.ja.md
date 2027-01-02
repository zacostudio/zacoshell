# 第三者に関する告知

[English](THIRD-PARTY-NOTICES.md) | [한국어](THIRD-PARTY-NOTICES.ko.md) | **日本語**

ZacoShell自体は[GNU Affero General Public Licenseバージョン3またはそれ以降のバージョン](LICENSE)（AGPL-3.0-or-later）で配布する。この文書は、ZacoShellのソースや実行ファイルに一緒に入っている他者の著作物とそのライセンスを記す。ライセンス本文は`licenses/`にある。

## 1. 実行ファイル（`zacosh.exe`）にリンクされるもの

| 名前 | 著作権者 | ライセンス | 本文 |
|---|---|---|---|
| Rust標準ライブラリ (`std`、`core`、`alloc`とそれが使うクレート) | The Rust Project Contributors | MITまたはApache-2.0 | `licenses/MIT.txt`, `licenses/Apache-2.0.txt` |
| `windows-sys`, `windows-link` | Microsoft Corporation | MITまたはApache-2.0 | `licenses/MIT-windows-rs.txt`, `licenses/Apache-2.0.txt` |

- Rust標準ライブラリには、そのプロジェクトが取り込んで使っているほかの著作物も入っている。全体の一覧はRustツールチェーンに付属する`share/doc/rust/COPYRIGHT-library.html`にある。ビルドに使うバージョンは`rust-toolchain.toml`に書いてある。
- CランタイムはMicrosoft Visual C++のものを静的にリンクする（`.cargo/config.toml`）。コンパイラーに付属するシステムライブラリであり、このリポジトリには入っていない。

## 2. リポジトリに入っている実行ファイル

`tests/linux/guest.elf`は`tests/linux/guest/`のソース（ZacoShellの一部、AGPL-3.0-or-later）を静的にリンクしたx86-64 Linux実行ファイルである。テストにだけ使い、`zacosh.exe`には入らない。その中に次のものが一緒にリンクされている。

| 名前 | 著作権者 | ライセンス | 本文 |
|---|---|---|---|
| musl libc | Rich Felkerほか (本文に記された人々) | MIT (一部のファイルは本文に記された別の寛容なライセンス) | `licenses/musl-COPYRIGHT.txt` |
| Rust標準ライブラリ | The Rust Project Contributors | MITまたはApache-2.0 | `licenses/MIT.txt`, `licenses/Apache-2.0.txt` |

## 3. ほかのプログラムから来た文言

ZacoShellのツールは、元のプログラムと**同じ出力**を出すことが目標である。そのため`--help`の文章、エラーと案内の文言、出力の形は元のプログラムのものに従い、多くの箇所で一字一句同じである。コードは新しく書いた。元のプログラムから来た文言には、そのプログラムのライセンスがそのまま適用される。下のライセンスはすべてAGPL-3.0-or-laterと一緒に配布できる。

| 元のプログラム | 該当するもの | ライセンス |
|---|---|---|
| GNU coreutils | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `install` `readlink` `truncate` `shuf` `realpath` `env` `sleep` `tee` `yes` `seq` `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `fold` `expand` `comm` `join` `split` `stat` `du` `df` `chmod` `chown` `chgrp` `od` `base64` `md5sum` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `mktemp` `basename` `dirname` `uname` `whoami` `id` `groups` `date` `expr` `timeout` `nproc` `hostname` | GPL-3.0-or-later |
| GNU grep, GNU sed, GNU awk(gawk), GNU diffutils(`diff`, `cmp`), GNU findutils(`find`, `xargs`) | 同じ名前のツール | GPL-3.0-or-later |
| GNU bash | シェルのエラーと案内の文言、組み込みコマンドの出力 | GPL-3.0-or-later |
| util-linux | `su` | GPL-2.0-or-later |
| rpm, dnf | `rpm`, `dnf`(`yum`) | GPL-2.0-or-later |
| GNU C Library | `getent` | LGPL-2.1-or-later |
| shadow-utils | `useradd` `usermod` `userdel` `groupadd` `groupmod` `groupdel` `gpasswd` | BSD-3-Clause (`licenses/shadow-utils-COPYING.txt`) |
| passwd (Red Hat) | `passwd` | BSD-3-ClauseまたはGPL-2.0-or-laterのうち、GPL-2.0-or-laterで使う |
| sudo | `sudo`, `visudo` | ISC (`licenses/sudo-LICENSE.md`) |

- 「またはそれ以降のバージョン」であるGPL・LGPLの文言は、GPLバージョン3の条件で使う。本文は`licenses/GPL-3.0.txt`にある。AGPLバージョン3とGPLバージョン3は、それぞれの第13条に従ってひとつのプログラムにまとめて配布できる。
- shadow-utilsとsudoのライセンス本文と著作権表示は`licenses/`にある。
- この表は、2026-12-30に79個のツールの`--help`出力を元のプログラムと比べて確認したものである。GNUのツールはインストールされているGNUプログラムの出力と、shadow-utils・util-linux・sudo・glibc・rpm・dnfは各プロジェクトのソースにある文言と比べた。後から加えた7つのツール(`install` `readlink` `sha224sum` `sha384sum` `sha512sum` `shuf` `truncate`)は、2027-01-02に同じ方法で比べた。`passwd`は元のソースを入手できず、比べていない。
- `ps`、`which`、`rev`、`time`のヘルプは新しく書いたもので、元のプログラムの文言と同じ行はない。

## 4. 独自に実装した形式とアルゴリズム

次のものは公開された仕様と論文を見て新しく書いたコードであり、ほかの実装のソースは入っていない: zstd（RFC 8878）、DEFLATEとgzip（RFC 1951、1952）、xzとLZMA2、cpio、RPMパッケージ形式、OpenPGP（RFC 4880）、MD5・SHA-1・SHA-256・SHA-512、SHA-512方式の`crypt`（Ulrich Drepperの仕様）、ELF、Shell Link（MS-SHLLINK）。

## 5. 入っていないもの

`dnf`と`rpm`がインストールするLinuxパッケージ（Rocky Linux、EPELなど）とその署名鍵は、実行時に各リポジトリからダウンロードする。ZacoShellのリポジトリと実行ファイルには入っておらず、各パッケージにはそのパッケージのライセンスが適用される。

## 商標

bash、Linux、Red Hat、Rocky Linux、Windowsなどの名前は各所有者の商標であり、ここでは互換の対象を指すためにだけ使う。ZacoShellはこれらと関係がない。
