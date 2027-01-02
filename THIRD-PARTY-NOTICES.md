# Third-party notices

**English** | [한국어](THIRD-PARTY-NOTICES.ko.md) | [日本語](THIRD-PARTY-NOTICES.ja.md)

ZacoShell itself is distributed under the [GNU Affero General Public License, version 3 or any later version](LICENSE) (AGPL-3.0-or-later). This document lists the works by other people that are included in the source or the executable of ZacoShell, and their licenses. The license texts are in `licenses/`.

## 1. What is linked into the executable (`zacosh.exe`)

| Name | Copyright holder | License | Text |
|---|---|---|---|
| Rust standard library (`std`, `core`, `alloc` and the crates they use) | The Rust Project Contributors | MIT or Apache-2.0 | `licenses/MIT.txt`, `licenses/Apache-2.0.txt` |
| `windows-sys`, `windows-link` | Microsoft Corporation | MIT or Apache-2.0 | `licenses/MIT-windows-rs.txt`, `licenses/Apache-2.0.txt` |

- The Rust standard library also contains other works that that project uses. The full list is in `share/doc/rust/COPYRIGHT-library.html`, which comes with the Rust toolchain. The version used for the build is stated in `rust-toolchain.toml`.
- The C runtime is that of Microsoft Visual C++, linked statically (`.cargo/config.toml`). It is a system library that comes with the compiler and is not included in this repository.

## 2. Executables included in the repository

`tests/linux/guest.elf` is an x86-64 Linux executable statically linked from the source in `tests/linux/guest/` (part of ZacoShell, AGPL-3.0-or-later). It is used only for testing and does not go into `zacosh.exe`. The following are linked into it.

| Name | Copyright holder | License | Text |
|---|---|---|---|
| musl libc | Rich Felker et al. (the people named in the text) | MIT (some files under other permissive licenses stated in the text) | `licenses/musl-COPYRIGHT.txt` |
| Rust standard library | The Rust Project Contributors | MIT or Apache-2.0 | `licenses/MIT.txt`, `licenses/Apache-2.0.txt` |

## 3. Wording that comes from other programs

The goal of ZacoShell's tools is to produce **the same output** as the original programs. So the text of `--help`, the error and informational messages, and the form of the output follow those of the original programs, and in many places they are identical character for character. The code is newly written. Wording that comes from an original program remains under that program's license. All of the licenses below can be distributed together with AGPL-3.0-or-later.

| Original program | What it applies to | License |
|---|---|---|
| GNU coreutils | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `install` `readlink` `truncate` `shuf` `realpath` `env` `sleep` `tee` `yes` `seq` `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `fold` `expand` `comm` `join` `split` `stat` `du` `df` `chmod` `chown` `chgrp` `od` `base64` `md5sum` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `mktemp` `basename` `dirname` `uname` `whoami` `id` `groups` `date` `expr` `timeout` `nproc` `hostname` | GPL-3.0-or-later |
| GNU grep, GNU sed, GNU awk (gawk), GNU diffutils (`diff`, `cmp`), GNU findutils (`find`, `xargs`) | The tools of the same names | GPL-3.0-or-later |
| GNU bash | The shell's error and informational messages, the output of builtins | GPL-3.0-or-later |
| util-linux | `su` | GPL-2.0-or-later |
| rpm, dnf | `rpm`, `dnf` (`yum`) | GPL-2.0-or-later |
| GNU C Library | `getent` | LGPL-2.1-or-later |
| shadow-utils | `useradd` `usermod` `userdel` `groupadd` `groupmod` `groupdel` `gpasswd` | BSD-3-Clause (`licenses/shadow-utils-COPYING.txt`) |
| passwd (Red Hat) | `passwd` | BSD-3-Clause or GPL-2.0-or-later; used under GPL-2.0-or-later |
| sudo | `sudo`, `visudo` | ISC (`licenses/sudo-LICENSE.md`) |

- GPL and LGPL wording that is "or any later version" is used under the terms of GPL version 3. The text is in `licenses/GPL-3.0.txt`. AGPL version 3 and GPL version 3 can be combined and distributed as one program under section 13 of each.
- The license texts and copyright notices of shadow-utils and sudo are in `licenses/`.
- This table was checked on 2026-12-30 by comparing the `--help` output of all 79 tools with the original programs. The GNU tools were compared with the output of installed GNU programs; shadow-utils, util-linux, sudo, glibc, rpm and dnf were compared with the wording in each project's source. The seven tools added later (`install` `readlink` `sha224sum` `sha384sum` `sha512sum` `shuf` `truncate`) were compared in the same way on 2027-01-02. `passwd` was not compared, because its original source could not be obtained.
- The help texts of `ps`, `which`, `rev` and `time` are newly written and share no line with the original programs.

## 4. Formats and algorithms implemented from scratch

The following is code newly written from published specifications and papers, and contains no source from other implementations: zstd (RFC 8878), DEFLATE and gzip (RFC 1951, 1952), xz and LZMA2, cpio, the RPM package format, OpenPGP (RFC 4880), MD5, SHA-1, SHA-256, SHA-512, SHA-512-based `crypt` (Ulrich Drepper's specification), ELF, Shell Link (MS-SHLLINK).

## 5. What is not included

The Linux packages that `dnf` and `rpm` install (Rocky Linux, EPEL and so on) and their signing keys are downloaded from each repository at run time. They are not included in the ZacoShell repository or executable, and each package is under that package's own license.

## Trademarks

Names such as bash, Linux, Red Hat, Rocky Linux and Windows are trademarks of their respective owners, and are used here only to refer to what ZacoShell is compatible with. ZacoShell is not affiliated with them.
