# ZacoShell 進行状況

[English](progress.md) | [한국어](progress.ko.md) | **日本語**

更新: 2027-01-02

現在: 計画した段階(S0~S9、T0~T9)をすべて終えた。残っているのは、速度をさらに上げる作業が2つ(下の T9.7 の最後の行)と、`docs/tool-audit.md`の「残っている作業」。ツール93個、テスト859個

## シェルの段階

- [x] S0 基盤 | ワークスペース、DDD の骨組み、テストランナー、`cargo dist`
- [x] S1 構文解析 | パーサーと AST
- [x] S2 単純コマンドの実行 | プロセスの実行、`PATH` の探索、変数と環境
- [x] S3 単語の展開 | ブレース・チルダ・パラメーター・算術展開、フィールド分割、グロブ
- [x] S4 リダイレクトとパイプライン | fd 表、here-document、パイプ、コマンド置換
- [x] S5 複合コマンドと関数 | `if` `while` `for` `case` `[[ ]]`、関数
- [x] S6 組み込みコマンド | 配列、`declare`、`printf`、`read`、`test`、正規表現など
- [x] S7 シグナルとジョブ | `&`、`wait`、`jobs`、`kill`、`trap`、Ctrl+C
- [x] S8 対話型 | プロンプト、行エディター、ヒストリー、自動補完、エイリアス、起動ファイル
- [x] S9 安定化
  - [x] プロセス置換 `<( )` `>( )` | リダイレクトの形はパイプ、引数の形は一時ファイル
  - [x] `${x@E}`、`${x~}`、`${x~~}`、`{var}>file`
  - [x] 呼び出しスタック: `FUNCNAME`の`main`、`BASH_LINENO`、`BASH_SOURCE`、`caller`
  - [x] `compgen`、`complete`、`compopt`、`ulimit`、`enable`、`bind`、`help`
  - [x] `SRANDOM`、`DIRSTACK`、`pushd -n`、`popd -n`
  - [x] 上の機能のスペック作成、全体のテスト・clippy・fmt | スペック297個が通過
  - [x] bash との違いの追加点検 | ビルドスクリプト風とユーティリティ風の例が bash と出力・終了コードとも同じ
  - [x] 性能測定 | 起動48ms、繰り返し・文字列・プロセス実行のすべてが Git Bash 以上
  - [x] 配布形態 | 静的 CRT、長いパスのマニフェスト
  - [x] 利用文書 | `docs/user-guide.md`
  - [x] 計画文書に S9 の決定事項を記録、`build/zacosh.exe` を更新
  - [x] ジョブ制御 | Ctrl+Z で停止、`fg`、`bg`、`jobs`、`kill -STOP`/`-CONT`、`exit` の警告。zsh の中と Linux プログラム（`less` など）でも動く。実際のコンソールで確認
  - [x] 中間点検（セキュリティ・性能） | 独立したレビュー二つ。大きな配列への代入が要素 20,000 個で数秒 → 0.3 秒、コマンドの場所を記憶。結果は `docs/tool-audit.md` の 0.1.20
  - [x] `--init-command 行` | 起動ファイルを読んだ後、そのコマンド行を 1 回実行してプロンプトに残る。タブを開いてコマンドを動かすプログラム用
  - [x] Microsoft Store のプレースホルダを飛ばす | `python`、`python3` が「Store からインストール」と言うだけの空のプログラムを拾わない。Linux と同じく `command not found` か、本物の Python
  - [x] Windows コンソールプログラムのジョブ制御 | フォアグラウンドの `cmd`・`powershell`・Windows 用エディタを仮想コンソール(ConPTY)で動かし、Ctrl+Z で止めて `fg` で画面を描き直す。zsh の中でも。`ZACOSH_NO_PTY` で切る。実際のコンソールで確認

## ツールセット

- [x] T0 共通基盤 | `zacosh-tools` クレート、GNU 方式のオプションパーサー、マルチコールディスパッチャー
  - [x] シェルの中で関数として実行 | プロセスを起動しない、`PATH`のプログラムより先に見つける
  - [x] 単独実行 | `build/bin/ツール.exe`(ハードリンク)、シェルが`PATH`の先頭に追加
  - [x] 最初のツール `basename`、`dirname` | スペック304個が通過
- [x] T1 ファイルの基本 | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `realpath` `env` `which` `sleep` `tee` `yes` `seq`
  - [x] GNU coreutils と出力を比較 | 同じスクリプトを Git Bash と並べて実行、スペック320個が通過
  - [x] `ls` | 長い形式、複数段の配置(ハングルの幅)、整列、色、再帰
  - [x] `ls`を GNU と同じに | 仮想コンソールで GNU `ls`と画面を照合し24通りが一致 (引用符、タブ、色、ブロック数)
  - [x] `ln -s` | 権限がなければディレクトリはジャンクションで、ファイルのリンクは開発者モードが必要
  - [x] コンソール入力 | Ctrl+C で`cat`、`read`がすぐ止まる、Ctrl+D が Linux のように入力の終わり
  - [x] `build/`に反映 | `zacosh.exe`と`build/bin/`のツール18個
- [x] T2 テキストストリーム | `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `rev` `fold` `expand` `comm` `join` `split`
  - [x] GNU と出力を比較 | 3組とも一致、スペック339個が通過
  - [x] ハングル | `cut -c`、`tr`、`fold`、`rev`、`wc -m`が文字単位で動作
  - [x] 速度 | 30万行で GNU ツールと同じか速い
  - [x] `build/`に反映 | ツール34個
- [x] ツールの違いの文書 | `docs/tool-differences.md` — GNU と違うところをツール別に整理
- [x] V 仮想パス | 外側は Linux、内側は Windows: `/home/ユーザー` `/tmp` `/c/…`、他人のスクリプトを直さずに実行
  - [x] パスの配置を確定 | ドライブ `/c/…`、ホーム `/home/ユーザー`、Windows プログラムには Windows のパスに変えて渡す
  - [x] パスの変換 | `pwd`が`/home/ユーザー/…`、`PATH`は`:`区切り、`C:/…`も入力として受け付ける
  - [x] 仮想フォルダー | `/tmp` `/bin` `/usr/bin` `/etc` `/mnt/c`、`ls /`に見える。ドライブは`/c`で開き、`/mnt`に並ぶ
  - [x] Windows プログラムの呼び出し | 引数と環境変数の仮想パスを`C:\…`に変えて渡す、`MSYS_NO_PATHCONV=1`で切る
  - [x] `sh`、`bash` の名前 | `#!/bin/bash`、`sh -c`が zacosh で実行される。ツールは`/usr/bin/ls`として見える
  - [x] 検証 | テスト326個、スペック344個が通過。`build/`に反映
- [x] T3 検索 | 正規表現エンジン、`grep`、`find`、`xargs` (ツール37個)
  - [x] 正規表現エンジン | 基本・拡張正規表現、後方参照、最長一致(POSIX)、エラー文言は Linux と同じ
  - [x] `grep` | GNU と出力を照合し100余りの場合が一致、色、文脈行、`-r`。速度は GNU の1.1~1.4倍の時間
  - [x] `find` | 条件式、演算子、`-exec` `-delete` `-printf` `-prune`。GNU と出力を照合して一致
  - [x] `xargs` | `-n` `-L` `-I` `-0` `-d` `-E` `-t` `-r` `-s`、終了ステータス 123/124/127。GNU と照合して一致
  - [x] `nl -b p`、`tac -r` | 正規表現が必要なため後回しにしていたオプション
  - [x] 検証 | テスト333個、スペック361個が通過。`build/`に反映、違いの文書を更新
- [x] T4 `sed` | ストリームエディター (ツール38個)
  - [x] スクリプトの解釈 | コマンド、アドレスと範囲、`s`のフラグ、`a` `i` `c`のテキスト、ラベル。エラー文言と位置は GNU と同じ
  - [x] 実行 | パターンスペースとホールドスペース、`n` `N` `D` `P`、分岐、`r` `w`、`-i` `-n` `-E` `-s` `-z`
  - [x] 検証 | GNU sed 4.9 と9組(数百通りのコマンド)が一致。テスト339個、スペック370個が通過。速度は GNU より速い
- [x] T5 `awk` | パターン処理言語 (ツール39個)
  - [x] 言語 | 字句・構文解析、関数と配列パラメーター、`printf`の書式。構文エラーの行と`^`の位置は gawk と同じ
  - [x] 実行 | レコードとフィールド、`FS`・`RS`の各方式、`getline`の6つの形、出力ファイルとパイプ、組み込み関数35個
  - [x] コマンドの実行 | `system()`とパイプのコマンドラインを zacosh が直接実行 (他のシェルを起動しない)
  - [x] 検証 | gawk 5.4.1 と8組(数百通りのプログラム)が一致。テスト350個が通過。速度は gawk の1.0~2倍の時間 (T8 でさらに磨いた)
- [x] T6 ファイル情報と比較 | `stat` `du` `df` `chmod` `diff` `cmp` `od` `base64` `md5sum` `sha1sum` `sha256sum` `mktemp`
  - [x] ハッシュと符号化 | `md5sum` `sha1sum` `sha256sum` `base64` `cmp` `mktemp` — GNU と4組が一致 (全部で45個)
  - [x] ファイル情報 | `od` `stat` `chmod` `du` `df` — GNU と出力が一致。Windows にない権限・所有者・i ノードは`ls -l`と同じ規則で作り出す (全部で53個)
  - [x] 比較 | `diff` — 通常・ユニファイド(`-u`)・コンテキスト(`-c`)・ed・RCS 形式、ディレクトリの比較(`-r`、`-N`、`-x`)、空白・大文字小文字の無視。GNU diff と同じ順序で計算するので、無作為のファイル900組の出力がすべて同じ (全部で54個、テスト439個)
- [x] T7 システム | `ps` `uname` `whoami` `hostname` `id` `date` `expr` `time` `timeout` `nproc`
  - [x] `uname` `whoami` `id` `hostname` `nproc` `date` `expr` `time` `timeout` `ps` — Win32 API で直接照会。`expr`・`timeout`・`date -d`は GNU と比べて一致、`ps`は procps の形。ツールが起動したコマンドに時間制限をかける経路をシェルに追加 (全部で64個、テスト447個)
- [x] T8 性能とセキュリティの点検 | すべてのツールを1つずつ点検し、`docs/tool-audit.md`に結果を残す
  - [x] 性能 | 大きな入力の58通りのコマンドを GNU と比べた。`split` `tr` `sort -k` `rev` `head -n` `od`を直した
  - [x] 堅牢性 | 異常な入力218通り。パニック4件、メモリの暴走2件、正規表現の指数時間(ReDoS)1件を直した
  - [x] セキュリティ | リンクをたどる削除なし、引数の再解釈なし。`sed -i`の一時ファイル、`diff -r`の循環、`xargs`・`od`の閉じたパイプを直した
  - [x] 入れた機能 | `/dev/zero` `/dev/urandom` `/dev/random`、PATH なしで呼んだコマンドの既定の検索パス
  - [x] 結果 | `docs/tool-audit.md`。テスト450個が通過
- [x] T9 Linux プログラムの実行 | **最も重要な機能。** RedHat 系のパッケージをシェルの中にインストールし、Linux の実行ファイルを自動で実行 (Rosetta 2 のように)
  - [x] T9.0 調査と設計 | `docs/linux-runtime.md`。実験で確認: 手で組んだ Linux の機械語が Windows プロセスの中で実行される(システムコール1回あたり約3µs)、FS レジスターは例外ハンドラーで復元
  - [x] T9.1 パッケージの読み取り | `rpm` ツール: インストール(`-i` `-U` `-ivh`)、照会(`-q` `-qa` `-ql` `-qi` `-qf` `-qp` `-qR`)、削除(`-e`)。RPM ヘッダー、cpio、zstd の展開を自前で実装。実際の Rocky Linux 9 パッケージで確認。依存関係・ファイルの衝突・ハッシュの検査を含む。インストールした Linux プログラムは`/usr/bin`から名前で実行される。xz・gzip の展開と署名の検査は T9.2 で
  - [x] T9.2 リポジトリ | `dnf`(`yum`) ツール: `install` `remove` `upgrade` `list` `info` `search` `provides` `repolist` `makecache` `clean`。HTTPS ダウンロード(WinHTTP)、gzip の展開、一覧(XML)の読み取り、依存関係の解決(条件付き依存関係を含む)、ミラーリストとミラーの切り替え、チェックサムの確認。空のルートで`dnf install -y python3`の1行により40個のパッケージが約10秒でインストールされ、実行される。既定のリポジトリは Rocky Linux 9。EPEL(xz の展開)と署名(GPG)の確認は T9.7
  - [x] T9.3 静的 ELF の実行 | `zacosh --linux-exec ファイル`で静的な Linux プログラムが実行される。Rust+musl で作った669KBのプログラムが引数・メモリ・ファイル・時計・標準入出力・終了ステータスまで正しく動作。システムコール70個余り
  - [x] T9.4 動的リンク | パッケージの glibc と`ld-linux`をそのまま読み込んで実行。Rocky Linux 9 のパッケージ42個をインストールして`tree`、`gawk`、`jq`、`python3`(3.9、`ssl`・`sqlite3`・`ctypes`を含む)がそのまま実行される。計算中心の Python のループが Windows 用 Python の約90%の速度
  - [x] T9.7 仕上げ | インストールスクリプト、HTTPS、リンク、パッケージ署名の確認、xz(EPEL)、プロセス間で共有するメモリ、ファイルロック、大文字小文字だけが違う名前
    - [x] インストールスクリプトの実行 | `%pre` `%post` `%preun` `%postun`を zacosh で実行(2分制限、失敗は警告)。スクリプトが終わった後にリンクを置き直す
    - [x] HTTPS | `ca-certificates`のスクリプトが証明書バンドルを作り、Linux の Python の`urllib`が HTTPS で200を受け取る
    - [x] リンクのシステムコール | `symlink` `symlinkat` `link` `linkat`。権限がなければハードリンクかコピー。シェルの`ln -s`も同じに変えた
    - [x] パッケージ署名(GPG)の確認 | OpenPGP パケットの読み取りと RSA の確認を自前で実装。実際の Rocky Linux 9 パッケージ58個が実際の鍵で確認される。鍵が違えばインストールを拒否
    - [x] xz の展開 (EPEL) | `.xz`のコンテナーと LZMA2 を自前で実装。EPEL 9 が既定のリポジトリに入る。`dnf install htop`を確認
    - [x] プロセス間で共有するメモリ (`multiprocessing`) | `MAP_SHARED`を Windows のセクションで、プロセス間の futex を名前付きイベントで。Python の`multiprocessing`全体と`shared_memory`を確認
    - [x] ファイルロック (`fcntl` `F_SETLK`、`flock`) | sqlite がこれなしでは書けなかった。プロセス4つが同時に書いてもよい(WAL を含む)
    - [x] 大文字小文字だけが違うファイル名 | パッケージが作るディレクトリで Windows のディレクトリ単位の大文字小文字の区別を有効にする。`terminfo/E`と`terminfo/e`が別々にインストールされる
    - [x] 存在しない場所を指すリンク | シンボリックリンクの権限がない Windows ではリンク台帳で真似る。`alternatives`が動く。ファイル依存関係にディレクトリと`%ghost`ファイルを含める(`git-core`、`curl`のインストールがこのためにできなかった)
    - [ ] 後回し: `fs:` 命令のジャンプ、`fork` のメモリコピーの削減 | 速度だけの問題。動作には影響なし。`fork`1回に約25ms、`fork`+`exec`に約40~65ms
    - [x] ソースからビルド | Linux 用の`gcc`・`make`で GNU hello を`configure` → `make` → `make check`まで。ファイル時刻の変更(`utimensat`など)、`ls -i`、Linux プログラムが呼んだ`uname`は`Linux`と答える
    - [x] 起動時間 | `syscall`の位置探しを省くか、書き留めておいた計画を再利用: `cc1` 245→60ms、`git` 122→39ms、`gcc -c` 436→176ms
  - [x] T9.5 プロセス | できたもの: スレッド(`clone`、`futex`)、パイプ、`poll`/`select`、`fork`/`vfork`/`execve`/`wait4`/`kill`、`syscall`をジャンプに書き換える(レッドゾーンの保護、30万回で0.16秒)、シグナル(ハンドラー、マスク、`SA_RESTART`、タイマー、`SIGCHLD`、Ctrl+C、プロセス間の送信、`SIGSEGV`ハンドラー、シェルの`kill`がハンドラーに届く)。ソケット(TCP、UDP、IPv6、UNIX ソケット、`socketpair`、DNS 設定)。`epoll`(レベル・エッジ・ワンショット)と`eventfd`
  - [x] T9.6 自動実行 | シェルがファイルの先頭(`\x7fELF`)で Linux プログラムを見分け、名前だけで実行。パイプ、`$(…)`、リダイレクト、`PATH`検索、切れたパイプの`SIGPIPE`(141)まで動作。`#!`が指す Linux インタープリターは T9.4 の後

## ユーザーと権限

Red Hat Enterprise Linux 9 と同じに (2026-12-29 に作り直した)。

- [x] ファイルごとの所有者・グループ・権限 | NTFS 拡張属性(`$LXUID`など)に書く。`chown`・`chgrp`・`chmod`、`umask`、スティッキービット、setgid ディレクトリ。シェル・ツール・Linux プログラムが同じ規則で検査
- [x] アカウント | `/etc/passwd`・`group`・`shadow`。`useradd`・`usermod`・`userdel`・`groupadd`・`groupmod`・`groupdel`・`gpasswd`・`passwd`・`su`・`getent`・`groups`
- [x] `sudo` | パスワード(SHA-512、`/etc/shadow`)、`/etc/sudoers`と`sudoers.d`(エイリアス、`NOPASSWD`、`Defaults`)、5分間の記憶、`env_reset`・`secure_path`、`-l` `-k` `-v` `-n` `-S` `-u` `-g` `-i` `-s` `-E`、`visudo`
- [x] `root` 権限 | 0.1.14 から Windows の昇格確認(UAC)なし。`sudo` はパスワードと `sudoers` だけを確かめ、`root` はシェルと Linux プログラムの中でだけ `root`
- [x] 以前ロックしたルートフォルダーを解く | 0.1.12 までに `sudo` がロックしたルートフォルダーは、シェルの起動時に一度昇格して解き、ホームを作る。その後は確認なし
- [ ] ロック解除を手で試す | 昇格が要る流れなので自動テストがない。ロックされた PC で人が一度試す必要がある
- [x] `dnf`・`yum` のグループ | `group list`・`info`・`install`・`remove`・`mark`、`groupinstall`などの古い名前、`install @グループ`。インストールと削除は`root`だけ(`rpm`も)
- [x] `dnf install ./ファイル.rpm` | ダウンロードしたパッケージファイルをどのフォルダからでも(Windows のフォルダも)インストールし、必要なものはリポジトリから取る
- [x] サービス | `systemctl`・`service`・`journalctl`。systemd のユニットファイルをそのまま読み、サービスごとに監督プロセスと名前付きの Job Object。`Restart=`、`Type=forking`(`PIDFile`)、`oneshot`、`enable`(ログイン時に起動)。nginx を `dnf` で入れて起動し、ページを取得するところまで確認。独立したレビューで出たものを修正(`docs/tool-audit.md` の 0.1.21)
- [x] サービスで残っていたもの(0.1.22) | タイマーユニット(`OnCalendar=` など、`list-timers`)、ターゲットユニット、`Requires=`・`Wants=`・`After=`・`PartOf=`、追加ファイル(`名前.d/*.conf`)、ほかのプロセスが送ったシグナルで動く `trap`、ソケットの対で開いたファイルを渡すこと(`SCM_RIGHTS`)、Linux の非同期ファイル入出力。ソケットとマウントのユニットは作らない(Windows の仕事である)
- [x] インストーラーが以前のバージョンを待つ(0.1.23) | インストールフォルダの実行ファイルで動いているシェル・ツール・サービスが終わるまで待ってからファイルを置き換える。Enter で飛ばす、`--no-wait`、人がいなければ 1 分
- [x] 使っていて出たターミナルの不具合(0.1.24) | Enter が Linux プログラムに改行一つで届く(`git` がユーザー名の末尾に CR を付けて読んでいた)、ログインの zsh の `exit` が Ctrl+C のあとでもウィンドウを閉じる、powerlevel10k で `exit` のあとウィンドウが 5 秒残っていたのをなくした(コンソールに残ったプログラムが `SIGHUP` を受け取る)
- [x] GNU `tar` が圧縮したアーカイブを作る(0.1.25) | Linux の `creat` システムコールがなかった。Windows の `tar.exe` は末尾に `/` の付いたフォルダで失敗する。`docs/tool-differences.md` に記載
- [x] 作業中に見つけた不具合と `dnf`(0.1.26) | パッケージが消えていたら(404)`dnf` が一覧を取り直す、Linux プログラムが Windows のタイムゾーンを使う、無視するシグナルが引き継がれる(`nohup`、`trap '' HUP`)、スクリプトが終わるときバックグラウンドのツールを待たない
- [x] バックグラウンドのサブシェルと残っていた制限(0.1.27) | グループ、サブシェル、リスト、パイプライン、関数をバックグラウンドにすると新しいプロセスが実行する(スクリプトは待たない)、グループや関数の中の `exec` のリダイレクトが残る、コマンド置換はほかの場所に書くジョブを待たない、`/etc/localtime` がタイムゾーンファイルへのリンク、無視するシグナルの小さな隙間、`ls -l` のリンクのエラー、同梱の `nohup`、`date` が `TZ` のタイムゾーン名を読む、`! コマンド &` の終了ステータスと隠れていた読み取り専用のエラー
- [x] より Linux に近い Linux プログラムの実行と、システムフォルダの保護(0.1.28) | 疑似端末(`tmux`、`vim`)、Unix ソケット、名前付きパイプ、ファイルロック、共有メモリ、`chroot`(`rpm --root`)、シグナルとジョブ制御。シェルとツールと Linux プログラムがリンク台帳とマウント表を共に使う。システムフォルダへのリンクは作らず、`rm`、`mv`、`chmod -R`、`userdel -r` はそうしたフォルダに触れない。3 番以上のディスクリプタがプログラムに届く(`flock`)、`kill` がプロセスグループを受け取る、新しいツール `mkfifo` と `mknod`。独立したレビュー三つ
- [x] 速くなった `rm -r` と `cp -r`、フォルダとして書いたリンク(0.1.29) | ファイルが多いとき `rm -r` は半分、`cp -r` は 40% 少ない時間。リンクから入ったフォルダで `find .`、`ls -l`、`du` が中身を見る。`cp -r dir/. link`、`cp -r link/ new`、`cp -rH`。独立レビュー
- [x] 新しいツール、並列の `make`、シェルと同じに探すプログラム(0.1.30) | `install`、`readlink`、`shuf`、`truncate`、より大きい SHA-2 チェックサム。`make -jN` が止まらない。ない `f` を `f.exe` とみなさない
- [x] Linux プログラムがファイルをより速く調べて開く(0.1.31) | zsh のプロンプトがより早く出る
- [x] Linux プログラム | シェルと同じユーザーで動く(`getuid`、所有者、権限ビット、`chown`・`chmod`システムコール)
- [x] セキュリティ・性能の点検 | 独立したレビューを含む。致命的なもの3件(値が`00`の`root`の主張、実行ファイルのすり替え、ルートフォルダーのすり替え)とその他の10件を直した。読み取り側の速度は権限の作業前と同じに戻した。結果と残った限界は`docs/tool-audit.md`
- [x] 名前 | 正式名称は **ZacoShell**(空白なし。インストールされたアプリ、スタートメニュー、Windows Terminal のプロファイル、インストールの案内、`--version`、文書の題名)。コマンドとファイルに使う名前は`zacosh`(実行ファイル、メッセージ、`ZACOSH_*`、データフォルダー、クレート)。以前の`zbsh`データフォルダーは初回実行時に移し、古いキャッシュは捨てる
- [x] 文書 | 違いは`docs/tool-differences.md`の「ユーザーと権限、sudo」、使い方は`docs/user-guide.md`、点検は`docs/tool-audit.md`

## 配布

- [x] インストールファイル | `cargo installer` → `build/zacosh-<バージョン>-setup.exe`(`zacosh.exe`自身)。ユーザーフォルダーにインストール、`PATH`、Windows Terminal のプロファイル、スタートメニューのショートカット、「インストールされているアプリ」への登録。上書きインストール(動いていても)、`zacosh --uninstall`(自分自身まで消す)。管理者権限なし。`docs/installer.md`
- [x] アイコン | 暗いターミナルの背景に緑色の Z と白いカーソル(`crates/zacosh/zacosh.ico`、描くスクリプトは`xtask/icon.py`)。`zacosh.exe`に埋め込み、インストールファイル、スタートメニュー、「インストールされているアプリ」のすべてに表示される。リソースコンパイラーなしでビルドスクリプトが直接埋め込む。0.1.8
- [x] ライセンス | AGPL-3.0-or-later。`LICENSE`、`THIRD-PARTY-NOTICES.md`(Rust 標準ライブラリ、`windows-sys`、musl、GNU などに由来するヘルプの文言)、`licenses/`、すべての`Cargo.toml`に表示。公開する場所は`github.com/zacostudio/zacoshell`
- [x] 文書を3言語で | すべての文書を英語(`名前.md`)、韓国語(`名前.ko.md`)、日本語(`名前.ja.md`)で置く。文書の先頭に言語を切り替える行。原文は韓国語版で、直すときは3つの版を一緒に直す
- [x] 公開前の整理 | 著作権表示はZacoStudio。79個のツールの`--help`を元のプログラムと比べ、告知ファイルの表を合わせた。shadow-utils・sudoのライセンス本文を追加。文書から個人のパスを削除
- [x] GitHubリリース | リポジトリはGitHub(`zacostudio/zacoshell`)だけを使う。`v<バージョン>`タグをプッシュするとワークフローがインストーラーを作ってリリースに添付する(テストが通ったときだけ)。`master`とタグは保護されている(強制プッシュ・削除・移動の禁止)。0.1.9からこの方式
- [x] CI | コミットとプルリクエストごとにフォーマット・リント・テスト。ランナーが管理者権限のため、テストは一般ユーザーで実行する。最初の実行で見つかったもの: `cmd.exe`から起動したシェルがプログラムをひとつも実行できなかったバグ(`=C:`のような隠し環境変数を拒否していた)を修正、ディスクの大きさによって壊れていた`stat -f`のスペックを修正。0.1.10としてリリース
- [x] Linuxプログラムの`/proc` | Windowsが知らせるものから作った読み取り専用の`/proc`(`stat`、`meminfo`、`cpuinfo`、`uptime`、`loadavg`、`mounts`、プロセスごとの`stat` `status` `statm` `comm` `cmdline`)。`statfs`はディスクの実際の大きさを返す。`btop`(EPEL)が起動してCPU・メモリ・ディスク・プロセスを表示し、`q`で終了することをコンソールで確認
- [x] Linuxプログラムの端末 | 端末設定(`termios`)がコンソールに反映される: 行単位/文字単位の入力、エコー、`VMIN`/`VTIME`、文字単位ではキーがエスケープシーケンスで届く。終了時に元に戻す。`TERM=xterm-256color`と`COLORTERM=truecolor`が既定値。ウィンドウサイズ変更の通知(`SIGWINCH`)はまだない
- [x] ホームをルートフォルダーの中へ | `/home`と`/root`がシェルのルートフォルダーの中にあり、Windowsのユーザーフォルダーにドットファイルがたまらない。両方のホームに`.bashrc` `.bash_profile` `.profile`を置く。Windowsプログラムには引き続きWindowsのユーザーフォルダーを`HOME`として知らせる。対話シェルはホームで始まる
- [x] 使ってみて見つけたもの (0.1.11) | `/dev`に移動するとプログラムを起動できなかった問題、`/usr/bin`のワイルドカードがインストールしたプログラムを見つけられなかった問題、`which`がLinuxプログラムを見つけられなかった問題を修正。Windows Terminalのプロファイルにアイコン
- [x] より Linux らしく (0.1.12) | ウィンドウサイズが変わると `SIGWINCH`。端末設定はプログラムが終わっても残る(`stty -echo`)。`/proc` と `/sys` をシェルのツールも見る(`cat /proc/meminfo`)。ネットワークデバイス: netlink(`getifaddrs`、`ip addr` `ip link` `ip route`)、ソケットの ioctl、`/sys/class/net`、`/proc/net/dev` `/proc/net/route`。ロードアベレージの見積もり、`cmdline` に引数。`/dev/tty`(`ls | less`)、`/proc/self/fd` `/dev/fd` `/dev/stdin`、`ls -l /dev/null` が文字デバイスとして見える。`btop`(ネットワーク欄まで)、`top`、`free`、`vmstat`、`nano`、`vi`、`less` で確認
- [x] 実際の設定で確認 | このコンピューターにインストールして「インストールされているアプリ」への登録、スタートメニュー、`PATH`、Windows Terminal のプロファイル(`wt -p ZacoShell`)を確認し、アンインストール。アンインストール後の`PATH`がインストール前と同じ

## その他

- [x] 最初のコミットとプッシュ | シェルの段階(S0~S9)を`origin/master`に上げた
- [x] 以後のコミット | 段階ごとに`master`にコミットし、`origin/master`に上げる
