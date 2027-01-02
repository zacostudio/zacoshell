# ZacoShell 利用案内

[English](user-guide.md) | [한국어](user-guide.ko.md) | **日本語**

ZacoShell(コマンド名 `zacosh`)は Windows で動く bash 互換シェルである。実行ファイル `zacosh.exe` 1 つでできており、ほかのシェルやランタイムを呼び出さない。この文書には、何ができるか、そして Linux の bash とどこが違うかを記す。ここにないものは bash 5.3 と同じように動作することが目標である。

## はじめに

- ビルド: `cargo dist`。結果は `build/zacosh.exe` である。
- インストール: `cargo installer` が作った `build/zacosh-<バージョン>-setup.exe` を実行する。`PATH`、Windows Terminal のプロファイル、スタートメニューのショートカットができる。アンインストールは `zacosh --uninstall`。詳しくは [installer.md](installer.ja.md)。
- 対話的に使う: ターミナルで `zacosh`。起動時に `~/.bashrc` を読む(`-l` なら `~/.bash_profile`、`~/.bash_login`、`~/.profile` のうち最初にあるもの)。
- ターミナルで最初に起動した対話シェルは、ロゴと版番号、現在の時刻を表示する。シェルの中から起動したシェル、`-c`、スクリプトの実行では表示しない。消す方法は三つある: `zacosh --no-logo` で起動する(シェルを抱えるターミナルプログラムが自分のロゴをすでに表示するとき)、環境変数 `ZACOSH_LOGO=0` を与える、ホームに空のファイル `.hushlogin` を作る(`touch ~/.hushlogin`)。`NO_COLOR` があれば色なしで表示する。
- スクリプトの実行: `zacosh script.sh 引数…`、`zacosh -c 'コマンド'`、または標準入力から。
- オプション: `-c`、`-i`、`-l`/`--login`、`-s`、`--norc`、`--noprofile`、`--rcfile ファイル`、`--init-command 行`(起動ファイルを読んだ後、最初のプロンプトの前にそのコマンド行を一度実行してプロンプトに残る。プロンプトで打ったものとして読む。対話シェルでだけ意味があり、`-c` やスクリプトと一緒に指定すると無視する)、`--version`、そして `set` のオプション(`-e`、`-u`、`-x`、`-o 名前` など)。

Windows Terminal のプロファイルにコマンドラインとして `C:\…\build\zacosh.exe -l` を入れれば、既定のシェルとして使える。

## できること

- 文法: パイプライン、`&&` `||` `;` `&`、リダイレクトのすべて(ヒアドキュメント、ヒアストリング、`&>`、`{名前}>ファイル`)、`if` `while` `until` `for` `for (( ))` `case`(`;&` `;;&` を含む) `select`、`[[ ]]`(`=~` を含む)、`(( ))`、関数、`{ }`、`( )`、`time`、`!`。
- 展開: ブレース、チルダ、パラメータ(bash の演算子すべて: `${x:-}` `${x#}` `${x/a/b}` `${x^^}` `${x~}` `${x:1:2}` `${x@Q}` `${!x}` `${!prefix*}` など)、コマンド置換、算術、プロセス置換、フィールド分割、グロブ(`extglob`、`globstar`、`nullglob`、`dotglob`、`nocaseglob` を含む)、`$'…'`。
- 変数: インデックス配列と連想配列、整数・読み取り専用・エクスポート・大文字小文字の属性、名前参照(`declare -n`)、ローカル変数、`RANDOM` `SRANDOM` `SECONDS` `LINENO` `EPOCHSECONDS` `PIPESTATUS` `FUNCNAME` `BASH_SOURCE` `BASH_LINENO` `DIRSTACK` のような特殊変数。
- 組み込みコマンド: `.` `:` `[` `alias` `bg` `bind` `break` `builtin` `caller` `cd` `command` `compgen` `complete` `compopt` `continue` `declare` `dirs` `disown` `echo` `enable` `eval` `exec` `exit` `export` `false` `fg` `getopts` `hash` `help` `history` `jobs` `kill` `let` `local` `mapfile` `popd` `printf` `pushd` `pwd` `read` `readarray` `readonly` `return` `set` `shift` `shopt` `source` `test` `times` `trap` `true` `type` `typeset` `ulimit` `umask` `unalias` `unset` `wait`。
- ジョブとシグナル: バックグラウンド実行、`wait`(`-n`、`-p` を含む)、`jobs`、`kill`、`trap`(`EXIT` `ERR` `DEBUG` `RETURN` とシグナル)、Ctrl+C。
- 対話: `PS1`/`PS2`/`PROMPT_COMMAND`(bash の `\u \h \w \$` などの表記すべて)、emacs 方式の行編集、ヒストリ(`~/.bash_history`、Ctrl+R)、Tab 補完(コマンド・ファイル・変数)、エイリアス、ハングルのような全角文字。

## Linux の bash と違う点

### パスとファイル

- パスは Linux のように見える。ホームは `/home/ユーザー`、一時フォルダは `/tmp`、ドライブは `/c` `/d` である。実際には Windows のフォルダであり、Windows は変わらない。下の「Linux のように見えるパス」に配置がある。Windows のパス(`C:/Users/me`、引用符の中の `'C:\Users\me'`)もどこでも受け付ける。
- `PATH` は Linux のように `:` で区切る(`/usr/bin:/c/Windows/System32`)。Windows のプログラムには `;` で区切った Windows の形で渡される。コマンドを探すときは `PATHEXT` の拡張子(`.exe`、`.cmd` など)を付けて試す。`which git` と `command -v git` は付けた `.exe` を除いて表示し(`/c/Program Files/Git/cmd/git`)、その名前でも実行できる。拡張子のないファイルは、Linux プログラム(ELF)であるか `#!` で始まれば `which` が見つける。ファイル名は大文字と小文字を区別しない。
- `/dev/null` は `NUL`、`/dev/tty` はコンソール、`/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd/N` はシェルの該当する fd に置き換えて開く。そのほかのデバイスファイルはない。`/dev` 自体はルートフォルダにある本物のフォルダなので、`cd /dev` ができ、そこからプログラムを起動できる。`/proc` と `/sys` はシェルとシェルのツールにも見える(`cat /proc/meminfo`、`ls /proc`、`cat /proc/loadavg`)。Windows が報告する値から作った読み取り専用の情報である。
- 実行権限ビットがない。`[ -x ファイル ]` は、実行できる拡張子であるか `#!` で始まるファイルであれば真である。`umask` は値を覚えるだけである。`ulimit` は常に `unlimited` で、変更の要求は受け取るだけである。
- 行末の CR: スクリプトの CRLF の行末は LF のように読む。`read` とコマンド置換も行末の CR を捨てる。そのため、Windows のエディタで書いたスクリプトと Windows のプログラムの出力がそのまま動く。

- `ln -s` は設定なしで使える。Windows の設定で開発者モードを有効にしているか管理者権限なら、Windows の本物のシンボリックリンクを作る。そうでなければリンクを ZacoShell の台帳に記録する: シェルとそのツール、Linux プログラムには、リンク先がないときもリンクとして見え、Windows プログラムにはその場所に置いたジャンクション(フォルダー)かハードリンク(ファイル)が見える。ハードリンク(`ln`)は権限なしでできる。
- `ls -l` の権限とリンク数は Windows にない情報なので近似値である。読み取り専用属性と実行ファイルかどうかだけを反映する。所有者は下の「ユーザーと権限」の規則で決まる。
- コンソールでの入力の終わりは、Linux のように行頭の Ctrl+D である(`cat > ファイル` など)。Windows 方式の Ctrl+Z と Enter も使える。シェルが実行したほかのプログラム(`python` など)は自分の方式で読むので、Ctrl+Z しか使えないことがある。

### Linux のように見えるパス

zacosh の中でパスは Linux のように見え、実際には Windows のフォルダである。Windows には何もインストールせず、何も変更しない。

| zacosh の中のパス | 実際の場所 |
|---|---|
| `/c/…`、`/d/…` (`/mnt/c/…` も同じ) | ドライブ `C:\`、`D:\` |
| `/home/ユーザー` (`~`、`$HOME`) | `%LOCALAPPDATA%\zacosh\root\home\ユーザー` (ルートフォルダの中。`/root` もその中の `root` である) |
| `/tmp` | `%TEMP%` |
| `/bin`、`/usr/bin` | zacosh のツールフォルダ (`zacosh.exe` の隣の `bin`) |
| `/etc`、`/opt`、`/var`、`/usr/local` などそのほかの `/…` | `%LOCALAPPDATA%\zacosh\root` の下 (`ZACOSH_ROOT` で変えられる) |

- `pwd`、`$PWD`、プロンプト、`realpath`、`which` がすべてこの形で表示する。同じフォルダを指す名前が複数あれば、最も具体的なものを使う: `C:\Users\me\AppData\Local\Temp` は `/tmp`、`C:\Users\me\AppData\Local\zacosh\root\home\me` は `/home/me`、そのほかの `C:\x` は `/c/x` である。Windows のユーザーフォルダ `C:\Users\me` は `/c/Users/me` と表示される。
- ホームはシェルのルートフォルダの中にある。シェルと Linux プログラムがホームに作るファイル(`.bashrc`、`.bash_history`、`.config` など)が Windows のユーザーフォルダにたまらないようにするためである。Windows のユーザーフォルダには `/c/Users/ユーザー` で行く。
- Windows のプログラム(`git`、`python`、`cmd` など)には、`HOME` として Windows のユーザーフォルダを知らせる。そのため `git` は以前のように自分の `.gitconfig` を見つける。`HOME` がシェルのホームであるときだけそうなり、ほかの値に設定していれば、その値を変換して渡す。Linux プログラムとシェルのツールは `/home/ユーザー` を受け取る。
- シェルが引き継いだ `HOME` が Windows のユーザーフォルダでなければ(テストやほかのツールが設定した値)、その値をそのまま使う。対話型のシェルが Windows のユーザーフォルダで起動されると(Windows Terminal とスタートメニューはそのように起動する)、ホームから始まる。
- ホームに `.bashrc`、`.bash_profile`、`.profile` が 1 つもなければ、シェルが `/etc/skel` のファイルをホームに置く(`/root` とユーザーのホームの両方)。`/etc/skel` には `.profile` もある。
- 以前からインストールして使っていた場合: `/etc/passwd` の番号 1000 の行が `/home/ユーザー` に直される。Windows のユーザーフォルダにすでに作られたファイル(`.bash_history` など)はその場所に残り、移動されない。
- `#!/bin/bash`、`#!/bin/sh`、`#!/usr/bin/env bash` で始まるスクリプトは zacosh が実行する。`sh -c '…'`、`bash スクリプト` も zacosh である(ツールフォルダの `sh.exe`、`bash.exe`)。
- zacosh に入っているツールは `/usr/bin` のファイルとして見える: `type ls` は `ls is /usr/bin/ls`、`[ -x /usr/bin/env ]` は真である。
- Windows のプログラム(`git`、`python`、`cmd` など)を実行するときは、引数と環境変数に入っているこれらのパスが Windows のパスに変換されて渡される: `notepad /home/me/a.txt` は `C:\Users\me\AppData\Local\zacosh\root\home\me\a.txt` を開く。変換されるのは、引数全体(または `--オプション=` の後ろ)が `/c/…`、`/home/…`、`/tmp/…`、`/usr/bin/…`、`/etc/…` のように既知のルートで始まるときだけである。`/c`、`/all` のような Windows 式のオプションと `/api/v1` のような値はそのままである。
- 変換されないようにするには、コマンドの前に `MSYS_NO_PATHCONV=1`(Git Bash と同じ名前)か `ZACOSH_NO_PATHCONV=1` を置く。このときも `PATH` と `HOME` は Windows の形で渡される。
- Windows のプログラムが出力したパス(`C:\…`、`C:/…`)は変換しない。そのまま引数として使ってよい。
- `/?` のように `?` や `*` が入った Windows 式のオプションは、bash と同じようにファイル名に展開されることがある(`/?` は `/c /d` になる)。引用符で囲む: `cmd /c dir '/?'`。

### ユーザーと権限

Red Hat Enterprise Linux と同じである。シェルを使う人は `wheel` グループの一般ユーザーであり、システムは `root` のものである。

```sh
id                         # uid=1000(名前) gid=1000(名前) groups=1000(名前),10(wheel)
touch /etc/my.conf         # touch: cannot touch '/etc/my.conf': Permission denied
sudo touch /etc/my.conf    # [sudo] password for 名前:
sudo -i                    # root のシェル (プロンプトが # に変わる)。exit で抜ける
sudo dnf install gcc       # パッケージのインストールは root だけが行う
passwd                     # 自分のパスワードを変える
chsh -s /usr/bin/zsh       # ログインシェルを変える (sudo dnf install zsh の後で)
sudo useradd -m bob && sudo passwd bob
su - bob                   # bob のパスワードを尋ねる
sudo chown bob:bob ファイル; chmod 640 ファイル
sudo visudo                # /etc/sudoers を編集する (文法を検査する)
```

- **初めて `sudo` を使うとき**、2 つのことを 1 回ずつ行う。Windows が「このアプリがデバイスに変更を加えることを許可しますか?」(zacosh)と尋ねたら「はい」を押す。ログオフするまで再び尋ねない。そして、パスワードがまだないので、新しいパスワードを 2 回入力する。このパスワードは zacosh のものであり(`/etc/shadow`)、Windows アカウントのパスワードとは関係がない。
- 初めて昇格するとき、システムフォルダをロックするために少し時間がかかることがある。それ以降は zacosh の外のプログラムも `/etc` や `/usr` を変更できない。
- 最初にパスワードを決めずに抜けた場合は、`sudo` をもう一度実行する。昇格の確認からやり直す。
- パスワードは 5 分間、そのターミナルでは再び尋ねない。`sudo -k` で忘れさせる。
- パスワードなしで使うには、`sudo visudo` で `%wheel ALL=(ALL) NOPASSWD: ALL` の行を有効にする (Red Hat と同じ)。
- `sudo` の下の `PATH` は `/sbin:/bin:/usr/sbin:/usr/bin` である。Windows のプログラムはパスで呼び出す。
- 自分のホーム(`/home/名前`)、`/tmp`、ドライブ(`/c/…`)では `sudo` なしですべてできる。
- Linux との残りの違いは `docs/tool-differences.md` の「ユーザーと権限、sudo」の節にある。

### プロセス

- `fork` がない。サブシェル `( )`、パイプラインの各段、コマンド置換、バックグラウンドのシェルコマンドはシェルプロセスの中のスレッドとして動き、変数とカレントディレクトリはコピーを使う。外から見える動作は同じである。`$BASHPID` は `$$` と同じである。
- 外部プログラム 1 つを `&` で起動すると、`$!` はそのプロセスの ID である。シェルコマンド(関数、複合コマンド)を `&` で起動すると、`$!` はシェルが作り出した番号(100001 からの奇数)であり、`wait` と `kill` に使える。
- シェルは終了するとき、シェルの中で動いているバックグラウンドジョブが終わるのを待つ(bash は先に終了する)。外部プログラムは待たない。
- ジョブ制御: コマンドの実行中に Ctrl+Z を押すと、そのコマンドが止まってジョブになる(`[1]+  Stopped`)。`jobs` で一覧を見て、`fg` でフォアグラウンドに、`bg` でバックグラウンドに戻して続ける。`kill -STOP` と `kill -CONT` も使える。zsh などの Linux シェルの中でも同じである。ただし、ループや関数のようにシェルの中で動くコードを含むパイプラインは止まらず、Windows のコンソールプログラム(`cmd`、`powershell`、Windows 用のエディタ)も止まる。シェルが作る仮想コンソールの中で動くからである。この方式と合わないプログラムは、`export ZACOSH_NO_PTY=名前`(複数なら空白で区切る。`1` ならすべて)で、以前のようにコンソールを直接使わせる。`suspend` と `set -m` はない。
- `kill` はジョブのプロセスツリー全体を終了させる。Windows にはシグナルがないので、Windows プログラムにはどのシグナルを送っても強制終了になる。ほかの zacosh シェル(スクリプト)と Linux プログラムはシグナルをそのまま受け取る。スクリプトは `trap` を仕掛けてあればそれを動かし、なければ Linux と同じく終わる(終了ステータスは 128+シグナル)。`trap` は、動いていたコマンドが終わってから動く。シェル自身に送ったシグナル(`kill -USR1 $$`)も `trap` が受け取る。
- シグナルはコンソールイベントを置き換えたものである: Ctrl+C は `INT`、Ctrl+Break は `TERM`、ウィンドウを閉じる操作は `HUP` である。シグナル番号は Linux のものを使う。
- `.bat` と `.cmd` は `cmd.exe` が実行する。`#!` 行が `sh`、`bash`、`zacosh` を指すスクリプトは zacosh が直接実行する。そのほかの `#!`(例: `#!/usr/bin/env python`)は、`PATH` からそのプログラムを探して実行する。
- `exec コマンド` はプロセスを置き換えられない。コマンドを実行し、その終了ステータスでシェルを終了する。
- `UID`/`EUID` は管理者権限なら 0、そうでなければ 1000 である。`PPID` は実際の親プロセスである。

### プロセス置換

- リダイレクトに使ったもの(`while read … done < <(コマンド)`、`exec > >(コマンド)`)はパイプでつながり、bash のように同時に動く。
- 引数として使ったもの(`diff <(a) <(b)`、`tee >(コマンド)`)は一時ファイルのパスになる。Windows には `/dev/fd` がなく、名前付きパイプは受け取るプログラムがファイル情報を先に問い合わせたり 2 回開いたりすると壊れるためである。`<(コマンド)` はコマンドが終わった後の出力を保持しており、`>(コマンド)` のコマンドは、受け取ったコマンドが終わった後に動く。結果は同じだが、リアルタイムには流れない。終わらないコマンド(`<(tail -f ログ)`)は引数の形では使えない。パスは `/tmp/zacosh-…tmp` の形で(Windows のプログラムには `C:\…\Temp\zacosh-…tmp` として渡される)、コマンドが終わると削除される。

### 対話

- ヒストリ展開(`!!`、`!$`、`^a^b`)がない。`!` は普通の文字である。`fc` もない。
- 行エディタは emacs 方式だけである。`set -o vi`、`bind` によるキーの変更、`~/.inputrc` はない(`bind` はエラーなしで通過する)。
- プログラマブル補完がない。`complete` はエラーなしで通過し、`compgen` は名前の一覧を出すことにだけ使える。
- エイリアスは行を読むときではなく、コマンドを実行するときに展開される。`alias x=…; x` が同じ行ですぐに使え、予約語を生み出すエイリアス(`alias w=while`)は使えない。
- `help` は組み込みコマンドの一覧だけを表示する。コマンドごとの説明は bash のマニュアルを見る。

### そのほか

- `{名前}>ファイル` で開いた fd は、`exec` と一緒に使わなければ、そのコマンドが終わるときに閉じられる(bash は開いたままにする)。
- `read -e`(行エディタで読む)と `read -i` は受け取るだけである。
- `trap -p` と `kill -l` の順序は Linux のシグナル番号に従う。
- `coproc`、`enable -f`(組み込みコマンドの読み込み)、`enable -n`(組み込みコマンドの無効化)、`$"…"` の翻訳はない。
- ロケールは常に UTF-8 である。`LANG` と `LC_*` はシェルの動作を変えない。ソートと大文字小文字の変換は Unicode のコードポイント基準である。
- `TERM` と `COLORTERM` が設定されていなければ、シェルが `TERM=xterm-256color`、`COLORTERM=truecolor` をエクスポートする。

## Linux パッケージを使う

シェルの中で RedHat 系(Rocky Linux 9)のパッケージをダウンロードしてインストールし、その中の Linux プログラムをそのまま実行する。別に起動する仮想マシンやランチャーはない。シェルが Linux の実行ファイルを見分けて自動的に実行する。

```sh
sudo dnf install python3 jq # リポジトリから取得してインストール (依存するパッケージも一緒に)
python3 -c 'print(1+1)'     # インストールしたプログラムは名前で実行
echo '{"a":1}' | jq .a      # シェルのツールや Windows のプログラムとパイプで混ぜて使う
dnf search 単語             # 検索
dnf list installed          # インストール済みのもの
sudo dnf remove jq          # 削除
sudo rpm -i ファイル.rpm    # ダウンロードしておいたパッケージファイルのインストール
sudo dnf install ./ファイル.rpm # 手元のファイルを入れ、必要なものはリポジトリから取る
rpm -ql python3             # パッケージに入っているファイル

dnf group list                              # グループの一覧
sudo dnf group install "Development Tools"  # gcc、make、git などをまとめて
sudo yum groupinstall "Development Tools"   # yum と古い名前でも同じ
sudo dnf install @development               # こう書いても同じ
```

- `yum` は `dnf` と同じツールである。インストールと削除のコマンドには、Linux のように `sudo` を付けなければならない。
- "Development Tools" はパッケージ約 400 個(1GB ほど)で、インストールに時間がかかる。終われば Linux の `gcc` と `make` ですぐにコンパイルできる。

- パッケージはシェルのルートフォルダ(`/` が指す場所、既定値 `%LOCALAPPDATA%\zacosh\root`)の中にだけインストールされる。Windows のほかの場所には触れない。ルートフォルダを削除すると、インストールしたものがすべて消える。
- インストールしたプログラムは `/usr/bin` にシェルのツールと一緒に見える。`/usr/bin/py*` のようなワイルドカードにも一致する(`/bin` も同じ)。`PATH` に `/usr/bin` がなければ名前だけでは見つからない。管理ツールが置かれる `/usr/sbin`(`ip` など)と `/usr/local/bin` も、フォルダーがあればシェルの起動時に `PATH` に入れる。
- リポジトリの設定は `/etc/yum.repos.d/*.repo` である。初めて使うときに Rocky Linux 9 の BaseOS と AppStream が入る。
- Linux プログラムの中のスレッドと子プロセスが使える: Python の `threading`・`subprocess`・`os.fork`、GNU `make` が動作する。子として Windows のプログラムとシェルのツールを起動してもよい。`#!/usr/bin/env python3` で始まるスクリプトは、インストールした Linux の Python で実行される。
- Linux プログラムのシグナルが使える: ハンドラ、タイマー(`alarm`、`setitimer`)、GNU `timeout` コマンド、Ctrl+C が `SIGINT` として伝わり Python の `KeyboardInterrupt` が発生する。シグナルで死んだプログラムの終了ステータスは bash のように `128 + シグナル番号` である(`SIGTERM` なら 143)。
- シェルの `kill` は Linux プログラムにシグナルをそのまま伝える(`kill -USR1 %1`、`kill -TERM PID`)。プログラムのハンドラが受け取り、ハンドラがなければそのシグナルで死ぬ。
- Linux プログラムのネットワークが使える: TCP、UDP、IPv6、UNIX ソケット、DNS の名前解決(Windows の DNS サーバーを使う)。Python の `socket`、`http.server`、`urllib`(HTTP)、`asyncio` が動作する。
- パッケージのインストールスクリプトを実行する。そのため証明書バンドルが作られ、Linux プログラムの HTTPS が使える(Python の `urllib` で確認)。
- `dnf` は、取得したパッケージの署名(GPG)をリポジトリの鍵で確認した後にインストールする。
- Python の `multiprocessing`、sqlite のように、プロセス同士でメモリを共有したりファイルをロックしたりするプログラムも動く。
- Linux プログラムには `/proc` と `/sys` が見える(`/proc/stat`、`/proc/meminfo`、`/proc/cpuinfo`、`/proc/net/dev`、`/proc/<pid>/stat`、`/sys/class/net` など)。Windows が報告する値から作った読み取り専用の情報であり、プロセスは Windows のプロセスである(`chrome.exe` のような名前)。EPEL の `btop` が CPU、メモリ、ディスク、ネットワーク、プロセスを表示し、`top` `free` `uptime` `vmstat` `ip addr` `ip route` が動く。ロードアベレージは CPU 使用率から見積もった値であり、温度、コアごとの周波数、バッテリー、ディスク入出力は表示されない。
- パッケージのツールとシェルに入っているツールの名前が同じなら(`sed`、`ls`、`grep`、`bash` など。`coreutils` は他のパッケージを入れるときに一緒に入る)、シェルのものを使う。プロセスを起動しないのでずっと速く、Windows のパスを知っている。`sed --version` が `sed (zacosh)` と答えるのはそのためである。パッケージのものを使うには、ルートフォルダー側のパスで呼ぶ: `/c/Users/名前/AppData/Local/zacosh/root/usr/bin/sed --version`。
- Linux プログラムのターミナル設定がコンソールに反映される: 行単位の入力と文字単位(raw)の入力、エコー、Ctrl+C をシグナルとして受け取るか文字として受け取るか。raw 方式ではキーが UNIX のターミナルのようにエスケープシーケンスで届き、色とカーソル移動が使える。設定は Linux と同じく、プログラムが終わっても残る(`stty -echo` は `stty echo` をするまで続く)。ウィンドウサイズが変わるとプログラムに知らせる(`SIGWINCH`)。`nano`、`vi`、`less`(パイプで受けたものも)が動く。
- まだできないこと: Lua で書かれたインストールスクリプト。詳しくは `docs/linux-runtime.md` と `docs/tool-differences.md` の rpm、dnf の節にある。

## サービスを動かす

Linux のサービス(デーモン)は `systemctl` で起動し、停止する。ユニットファイルは systemd と同じ場所から同じ形式で読むので、パッケージが入れるものがそのまま使える。

```sh
sudo dnf install nginx
sudo systemctl start nginx       # 起動する。curl http://127.0.0.1/ で確かめる
systemctl status nginx           # 状態、プロセス、最後の記録
sudo systemctl reload nginx      # 設定を読み直させる
sudo systemctl enable nginx      # Windows にログインしたときに起動させる
sudo systemctl stop nginx
journalctl -u nginx -f           # サービスが書いたものを追いかけて見る
```

- 自分で作ったサービスは `/etc/systemd/system/名前.service` に置く。`ExecStart=` には Linux プログラム、シェルスクリプト、Windows プログラムのどれでも書ける。
- 起動、停止、有効化ができるのは `root` だけである(`sudo`)。状態は誰でも見られる。
- サービスはターミナルを閉じても動き続ける。有効にした(`enable`)サービスは、コンピュータの起動時ではなく Windows へのログイン時に起動する。
- サービスのほかに、タイマー(`名前.timer`、決まった時にサービスを起動する)とターゲット(`名前.target`、いくつかのユニットをまとめる)が使える。`systemctl list-timers` が次の回を見せる。`Requires=`・`After=` のような依存と順序、追加ファイル(`名前.service.d/*.conf`)にも従う。ソケットとマウントのユニットはない。詳しくは `docs/tool-differences.md` の「systemctl、service、journalctl」の節にある。

## 問題が起きたら

- bash で動くスクリプトが zacosh で違う動きをするなら、上の一覧にない限り、直すべきバグである。
- Linux プログラム(x86-64 ELF)をそのまま実行する。静的にリンクしたプログラムも、パッケージでインストールした動的リンクのプログラムも動く。`./プログラム` や `PATH` に置いた名前で呼び出せば、シェルが見分けて実行する。別に呼び出すランチャーはない。詳しくは `docs/linux-runtime.md` にある。
- UNIX ツール(`ls`、`grep`、`sed` など)はシェルに組み込んでいる途中である。今入っているのは `awk` `base64` `basename` `cat` `chmod` `cmp` `comm` `cp` `cut` `date` `df` `diff` `dirname` `du` `env` `expand` `expr` `find` `fold` `grep` `head` `hostname` `id` `install` `join` `ln` `ls` `md5sum` `mkdir` `mkfifo` `mknod` `mktemp` `mv` `nl` `nohup` `nproc` `od` `paste` `ps` `readlink` `realpath` `rev` `rm` `rmdir` `sed` `seq` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `shuf` `sleep` `sort` `split` `stat` `tac` `tail` `tee` `time` `timeout` `touch` `tr` `truncate` `uname` `uniq` `wc` `which` `whoami` `xargs` `yes` `rpm` `dnf` `yum` である。オプションと出力は GNU coreutils に従う。GNU と違うところは `docs/tool-differences.md` にまとめてある。入っているツールは `PATH` より先に使われ、まだないツールは `PATH` にあるほかの実装(Git for Windows のものなど)が使われる。何が入っているかは `compgen -b` や `build/bin/` フォルダでわかる。
