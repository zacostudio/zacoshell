# ZacoShellのツールとGNUツールの違い

[English](tool-differences.md) | [한국어](tool-differences.ko.md) | **日本語**

更新: 2027-01-01

zacoshに含まれるツール(`ls`、`cat`、`sort`など)が、LinuxのGNUツールと異なる動作をする箇所をまとめた文書である。ここにない動作はGNUと同じでなければならない。異なればバグである。

## 調査方法

- 同じスクリプトをzacoshとGit for Windowsのbash(GNU coreutils 8.32)で実行し、標準出力、標準エラー、終了ステータスを行単位で比較した。
- `ls`は端末のときとそうでないときで出力が異なるため、仮想コンソールに2つのプログラムを起動して画面を比較した(オプションの組み合わせ24通り)。
- Git for WindowsのツールはMSYSの上で動くため、Linuxと異なる箇所がある。そのような箇所ではLinux側に従い、下の「Git Bashと異なる箇所」に記した。
- `rev`はGit for Windowsにないため、util-linuxの文書を基準にした。

## すべてのツールに共通する違い

| 項目 | GNU (Linux) | zacosh | 理由 |
|---|---|---|---|
| 文字の順序 | ロケールの順序 (`en_US.UTF-8`なら`a A b B`) | 常にバイト順 (`LC_ALL=C`と同じ: `A B a b`) | ロケールデータがない。`sort`、`ls`、`comm`、`join`、`uniq`が該当する |
| メッセージの引用符 | UTF-8ロケールでは曲がった引用符`‘名前’` | まっすぐな引用符`'名前'` | CロケールのGNUと同じ |
| メッセージの言語 | ロケールに従う | 英語 | 翻訳データがない |
| パス | 実際のディレクトリ構造 | Linuxのように見える仮想パスである(`/home/ユーザー`、`/tmp`、`/c/…`)。`C:/…`や`\`で書いたパスも受け付ける | Windowsのフォルダーにつないだものである。配置は`docs/user-guide.md`にある |
| ルート`/`の内容 | 実際のディレクトリ | ドライブ(`c`、`d`)、`home`、`tmp`、`bin`、`usr`、`dev`、`mnt`とzacoshのルートフォルダーの内容 | 仮想フォルダーである |
| ファイル名の大文字と小文字 | 区別する | 区別しない。ただし`rpm`と`dnf`がシェルのルートの中に作ったディレクトリでは区別する | Windowsのファイルシステム。パッケージには大文字と小文字だけが異なる名前が入っている |
| 権限、所有者 | ファイルごとに記録された権限ビットと所有者 | 所有者はパスで決める(システムフォルダーは`root`、ホームとドライブはユーザー)。権限ビットは読み取り専用属性と実行ファイルかどうかで近似 | Windowsにない情報。下の「ユーザーと権限、sudo」の節 |
| デバイスファイル | `/dev`の下の実際のデバイス | `/dev/null`、`/dev/tty`、`/dev/zero`、`/dev/urandom`、`/dev/random`と、標準入出力を指す`/dev/stdin`、`/dev/stdout`、`/dev/stderr`、`/dev/fd/N`だけがある。読み書きができ、`ls -l /dev/null`はLinuxと同じく`crw-rw-rw- 1 root root 1, 3`と表示される。ツールにとって`/dev/stdin`は`-`と同じで、リンク`/dev/stdin`の指す先は常に`/dev/tty`に見える(パイプでも)。`/proc`と`/sys`もツールに見える(読み取り専用、[linux-runtime.ja.md](linux-runtime.ja.md))。`/dev`自体はルートフォルダーの本物のフォルダーなので、`cd /dev`ができ、そこからプログラムを起動できる | Windowsにないものをシェルが模倣する |
| プログラムに渡す名前付きパイプ | プログラムがそのパイプ自体を受け取る | 名前付きパイプにリダイレクトしたプログラムは普通のパイプを受け取り、内容はシェルが移す。プログラムが読む分だけを渡す。読み書き両用で開いたもの(`exec 3<>p`)は、シェルとツールの中、および標準入出力としては使えるが、3番以降のfdとしてプログラムには渡さない | Windowsのプログラムはルートフォルダーの名前付きパイプを直接使えない |
| 非常に長い行 | メモリが許す限り | 1行が2GiBを超えると`Cannot allocate memory`で終了する | ツールがシェルの中で動くため、メモリが尽きるとシェルも終了する。`docs/tool-audit.md`を参照 |
| コンソールでの入力の終わり | Ctrl+D | Ctrl+D、および行頭のCtrl+ZとEnter | Windowsの方式も受け付ける |
| ジョブ制御 (Ctrl+Z、`fg`、`bg`) | ターミナルがフォアグラウンドのプロセスグループに `SIGTSTP` を送る | シェルがそのコマンドと、それが起動したすべてのプロセスのスレッドを止め、`fg` と `bg` で再び動かす。Linux プログラムは Linux と同じく `SIGTSTP`(と `SIGCONT`)を受け取るので、`vim` や `less` は先に画面を戻す。プロンプトで打ったツールは、止められるように別のプロセスで動く。シェルのコードを含むパイプラインは止まらず、フォアグラウンドで動く Windows のコンソールプログラム(`cmd`、`powershell`、Windows 用のエディタなど)はシェルが作る仮想コンソール(ConPTY)の中で動くので、Ctrl+Z で止まり、`fg` で画面を描き直す(コマンド 1 つにつき約 17ms 余分にかかる。`ZACOSH_NO_PTY=名前` または `=1` なら以前のようにコンソールを直接使い、そのときは Ctrl+Z をそのプログラムが受け取る。ウィンドウを開くプログラムと、入出力を付け替えたコマンドは仮想コンソールを使わない)、ターミナルを読むバックグラウンドジョブは止まらない(`SIGTTIN`)。コンソールの Linux プログラムでは Ctrl+Z はもう入力の終わりではない | Windows には停止シグナルもプロセスグループもない |
| Microsoft Store のプレースホルダー (`python`、`python3`) | ない | コマンドを探すときは無いものとして扱う: `python3` は `command not found` になるか、`PATH` の後ろのフォルダにある本物が動く。`.exe` まで書いたパスで呼べばそのまま実行される。実際にインストールされた Store アプリ(`winget` など)はこれまでどおり見つかる | プレースホルダーは「ストアからインストールせよ」という案内を出すだけである。Linux には存在しないコマンドだ |

## ツールごとの違い

### ls

| 項目 | GNU (Linux) | zacosh |
|---|---|---|
| `-l`の権限 | 実際の権限ビット | 読み取り専用なら`w`なし。ディレクトリ、`PATHEXT`の拡張子、`#!`で始まるファイルに`x` |
| `-l`の所有者とグループ | 実際の名前 | どちらも`USERNAME`。`-n`なら1000 |
| `--sort=width`、`--zero` (coreutils 9) | あり | なし |
| 名前に含まれるタブ、改行 | 引用符で表記する | 同じ。ただしWindowsにはそのような名前のファイルがない |

端末に書くときの列の配置、名前の引用符(`'sp ace'`、`"it's"`)と桁揃えの空白、タブを使う列間の空け方、色コードはGNUと同じである。

### cp, mv, rm, ln, mkdir, rmdir, touch

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `cp` | 自分の中へのコピー (`cp -r d d/x`) | 8.32は`d/x`を作った後に失敗 | 何も作らずに失敗 |
| `cp`、`mv` | コピー先のエラー文言 | 8.32: `target 'x' is not a directory` | 9以降: `target 'x': No such file or directory` |
| `cp` | `-p`が保存するもの | 権限、所有者、時刻 | 属性と時刻 |
| `cp` | `--sparse`、`--reflink`、`-x`、`-Z` | あり | なし |
| `rm` | 読み取り専用ファイル | 端末なら確認してから削除する | 同じ。削除するときに読み取り専用属性を先に外す (Windowsはその属性があると削除できない) |
| `rm` | 開かれているファイル | 削除する | `Device or resource busy`で失敗 (Windowsが妨げる) |
| `rm -r`, `cp -r`, `mv` | 作業中のフォルダの名前の変更 | できる | そのフォルダの作業が終わるまで `Device or resource busy`(一度に一つか二つのフォルダ) |
| `mv` | 大文字と小文字だけが異なる名前 | 別のファイルである | 名前を変更する |
| `ln -s` | 開発者モードも管理者権限もないとき | 誰でも作れる | リンクをZacoShellの台帳に記録する。シェルとそのツール、Linuxプログラムには、書いた文字列と所有者、時刻をそのまま持つリンクとして見え、リンク先がないときや新しいファイルに置き換わったときも同じである。Windowsプログラムには代わりに置いたものが見える: フォルダーはジャンクション、ファイルはハードリンク(できなければコピー)、存在しないリンク先は何も見えない |
| `mkdir` | `-m` | 権限を設定する | 受け付けるだけ |
| `ln`、`cp -l` `-s` `-P` `-d` `-a`、リンクの`mv` | システムフォルダーへのリンク | 作成する | `Operation not permitted`で拒否し、理由を1行書く。下の「システムフォルダーへのリンク」を参照 |
| `rm -r`、`chmod -R`、`chown -R`、`chgrp -R` | 丸ごと扱えないようにするフォルダー | `/`。最初から防ぐのは`rm`だけで、ほかは`--preserve-root`が必要 | ドライブの最上位(`/c`)、Windows、Program Files、ProgramData、`/c/Users`、ユーザーのプロファイル、ZacoShellのフォルダーとルートも防ぐ。Windows、Program Files、ProgramDataの中のすべてと、これらを含むフォルダーも防ぐ。`--no-preserve-root`で解除する |
| `mv`、`find -delete` | 同じフォルダー | 制限なし | `mv`は移動しない。`find -delete`は上から始めたときその中に入らず、フォルダーごとに知らせ、残りを削除して1で終わる。解除するオプションはない |
| `rm`、`mv` | Windows、Program Files、ProgramDataの中の1つのファイル | 権限だけで決まる | 拒否する。`/c/Windows/Temp`とZacoShell自身のフォルダーは問題ない。`--no-preserve-root`で解除する。`mv`のこのオプションはここだけのもので、ファイルにだけ効く。そのようなファイルへの書き込みは防がない |
| `rm -r` | 末尾に`/`を付けたリンク (`link/`) | リンク先のフォルダーを空にしてから`Not a directory`で失敗する | リンクだけを削除する |

### システムフォルダーへのリンク

リンクを含むフォルダーを丸ごと削除するとき、リンクをたどるプログラムがあると本物のファイルが消える。そのためZacoShellは、次の場所へのリンクをシンボリックでもハードでも作成しない。

- ドライブの最上位(`/c`)と、この一覧のフォルダーを含むすべてのフォルダー
- Windowsフォルダー、Program Files、Program Files (x86)、ProgramDataと、その中のすべて
- `/c/Users`と各ユーザーのプロファイル(`/c/Users/名前`)。ドキュメントなどプロファイルの中のフォルダーは問題ない
- ドライブ最上位のSystem Volume Information、`$Recycle.Bin`、Recovery、起動ファイルとページファイル
- ZacoShellをインストールしたフォルダーと、Linuxのルートがあるフォルダー

この規則はリンクを作成または移動するときに確かめ、`rm -r`、`chmod -R`、`chown -R`、`mv`、`find -delete`、`userdel -r`、`usermod -m`が始まる前にもう一度確かめる。移動したフォルダーの中の相対リンクがこうした場所を指すようになることがあるが、そのフォルダーを削除してもリンクだけが消える。

`ln -s /c/work/project ~/project`は以前と同じく使える。メッセージは次のとおり。

```
ln: failed to create symbolic link 'x': Operation not permitted
ln: '/c/Windows' leads to a system folder or one above it: deleting such a link by mistake could delete the real files
```

### cat, tee, head, tail, wc

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `wc` | `-m`、`-L` | ロケールの文字 | 常にUTF-8の文字。ハングルは2桁 |
| `wc` | `--total` (coreutils 9) | あり | なし |
| `tail` | `-f`の方式 | ファイル記述子を追う (`--follow=name`なら名前) | 常に名前を追う。1秒ごとにサイズを見る |
| `tail` | `-f`で読み手側が終了 | すぐに気づいて終了する | 次に書き込むときに気づく |
| `tail` | `--pid`、`--max-unchanged-stats` | あり | 受け付けるだけ / なし |
| `tee` | `--output-error` | あり | なし (`-p`は受け付ける) |

### sort, uniq, comm, join

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `sort` | 大きな入力 | 一時ファイルに分けてソート | すべてメモリに載せる |
| `sort` | `-R`、`--random-source`、`--debug`、`--files0-from`、`--compress-program` | あり | なし |
| `sort` | `-S`、`-T`、`--parallel`、`--batch-size` | 動作を変える | 受け付けるだけ |
| `sort` | `-m` | ソート済みの入力をマージする | ソートする (ソート済みの入力なら結果は同じ) |
| `sort` | `-M` | ロケールの月名 | 英語の月名 |
| `uniq` | `--group` | あり | なし |
| `join` | 入力 | 行単位で読む | 2つのファイルをすべて読んでから結合する |

### cut, tr, paste, fold, expand, nl, tac, rev, split

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `cut` | `-c` | バイト (GNUは`-c`を`-b`のように扱う) | UTF-8の文字。`echo 한글 \| cut -c1`が`한`である |
| `cut` | `-d` | 1バイト | 1文字 (ハングルも可) |
| `tr` | ASCII外の文字 | バイト単位なのでハングルを壊す | 集合にハングルなどがあれば文字単位で置き換える |
| `tr` | 補集合の置き換え (`-c`)にハングルの集合 | (該当なし) | SET1にない文字はすべてSET2の最後の文字になる |
| `fold` | 幅 | 8.32はバイト | 画面の桁数 (ハングルは2桁)。`-b`ならバイト |
| `expand` | 幅 | バイト | 画面の桁数 |
| `nl` | `-b pBRE` (正規表現に一致する行だけ) | あり | 同じ |
| `tac` | `-r` (正規表現の区切り) | Emacs式の正規表現 (`+` `?`が繰り返し記号、`\+`は文字`+`)。末尾から逆向きに探す | 同じ。逆向きに探すことも模倣する (`--*`は`---`を3つと見る) |
| `split` | `--filter`、`-t`、`-n K/N`、`-n r/N` | あり | なし |
| `split` | 接尾辞が足りないとき | 長さを伸ばす (`-a`がなければ) | 同じ |
| `unexpand` | | あり | なし |

### seq, sleep, yes, basename, dirname, readlink, realpath, env, which

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `env` | コマンドの検索 | `PATH`の実行ファイル | シェルと同じ規則。ツールと組み込みコマンドも実行する |
| `env` | `-S`、`--block-signal`など | あり | なし |
| `which` | 出力 | 見つけたパス | 同じ。付け足して見つけた`.exe`はGit Bashのように取り除いて表示する (`/usr/bin/ls`、`/c/Windows/system32/cmd`) |
| `which` | 探す拡張子 | なし | `PATHEXT`の拡張子を付けて試す。拡張子のないファイルは、Linuxプログラム(ELF)であるか`#!`で始まれば見つける |
| `readlink -f`, `realpath` | 出力 | `/`で始まるパス | 同じ (仮想パス)。同じフォルダーの名前が複数あれば最も具体的なものである: `/c/Users/me/AppData/Local/Temp`は`/tmp` |
| `sleep` | 精度 | ナノ秒 | Windowsのタイマー (約1~15ms) |

### grep, find, xargs

正規表現エンジンは自作のものである。基本正規表現(BRE)と拡張正規表現(ERE)、GNU拡張(`\w` `\s` `\b` `\<` `\>` `\+` `\?` `\|`)、後方参照(`\1`~`\9`)を理解し、POSIXのように最左最長一致を選ぶ。エラー文言はglibcと同じである(`Unmatched ( or \(`など)。

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `grep` | `-P` (Perl正規表現) | あり | なし。`grep: Perl matching not supported in a --disable-perl-regexp build`で終了する (終了ステータス2) |
| `grep` | `-T` (タブ揃え) | あり | なし |
| `grep` | 文字の単位 | ロケールに従う | 常にUTF-8。`.`はハングル1文字に一致する。UTF-8でないバイトはどの文字にも一致しない |
| `grep` | 大文字と小文字の無視 (`-i`) | ロケールの規則 | Unicodeの単純な大文字小文字変換 |
| `grep` | バイナリファイル | `grep: ファイル: binary file matches` (標準エラー、3.5以降) | 同じ。NULバイトがあればバイナリと見なす |
| `grep` | `--color=auto` | 端末であり`TERM`が`dumb`でなければ色 | 端末なら色 (`TERM`がなくても) |
| `grep` | `-r`でたどる順序 | ディレクトリが返す順序 | 同じ (NTFSは名前順に返す) |
| `grep` | 後方参照のあるパターン | バックトラックして探す | 同じ。後方参照がなければ入力の長さに比例する時間で終わる |
| `grep` | 部分式の範囲 (`-o`とは無関係、`sed`・`awk`が使うもの) | POSIXの規則 (部分式も最長) | 全体の一致は最長、部分式はバックトラックの順序 (Perl式)。まれな場合にだけ異なる |
| `find` | `-perm`、`-printf %m %M` | Unixの権限 | `ls -l`と同じ近似値 (読み取り専用なら書き込みなし、実行可能な拡張子なら実行) |
| `find` | `-executable` | 実行権限 | ディレクトリであるか`PATHEXT`の拡張子 |
| `find` | `-newerBX`、`-newerXB`、`-printf %B` (作成時刻) | 4.8は読み取れない: `This system does not provide a way to find the birth time of a file.` | 使える。Windowsが記録した作成時刻を使う |
| `find` | `-D` | 診断を出力する | 同じ。組み込みコマンドや付属のツール、存在しないコマンドを実行するとき、`-D exec`のプロセス番号は`find`自身かシェルのものになる |
| `find` | 最適化が順序を変えるときの式の中の`,` (`find -size +4 , -type f`) | 4.8は両側を入れ替え、違う側の結果を使うことがある | 両側を入れ替えない。マニュアルのとおり最後の結果を使う |
| `find` | `-ok` | 端末から答えを読む | 標準入力から答えを読む |
| `find` | `-exec … {} +`がまとめる量 | 128KiBほど | 30000文字 (Windowsのコマンドラインの上限) |
| `find` | エラー文言の引用符 | 一部の文言は`` `-name' ``の形 | 同じ (findutilsにそのまま従う) |
| `xargs` | コマンドラインの上限 (`-s`の既定値と最大値) | 128KiBほど | 30000文字 |
| `xargs` | `-P` (同時に複数) | あり | 受け付けるだけで1つずつ実行する |
| `xargs` | `-p` (実行前に確認) | 端末から答えを読む | 尋ねるが答えを読めないため実行しない |
| `xargs` | `-o` (端末を標準入力に) | あり | 受け付けるだけ。実行するコマンドの標準入力は空である |
| `xargs` | `--show-limits` `--process-slot-var` | あり | 受け付けるだけ |
| `xargs`、`find -exec` | 実行するコマンド | プログラムだけ | シェルの中では組み込みコマンド(`echo`など)とツールも直接実行する。Linuxプログラム(`make`など)が起動すると、これらと`env`、`timeout`、`nohup`は、同じ`PATH`でシェルが見つけるものと同じコマンドを見つける。`cmd`やPowerShellから起動すると、Windowsプログラムだけを、Windowsの順序で探す |

### sed

GNU sed 4.9と比較した。コマンド(`s` `y` `p` `d` `a` `i` `c` `n` `N` `D` `P` `h` `H` `g` `G` `x` `b` `t` `T` `r` `R` `w` `W` `l` `=` `q` `Q` `F` `z`)、アドレス(`N` `$` `/正規表現/` `開始~間隔` `アドレス,+N` `アドレス,~N` `0,/正規表現/` `!`)、`s`のフラグ(`g` `p` `N` `i` `m` `w`)、置換文字列の`\U \L \u \l \E`、`-i`、`-n`、`-E`、`-s`、`-z`が同じである。エラー文言と`char N`の位置、終了ステータス(1、2、4)も同じである。

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `sed` | `e`コマンド、`s///e` (コマンドの実行) | あり | なし。`unknown command`で終了する |
| `sed` | `--debug` | スクリプトと実行の過程を表示する | 受け付けるだけ |
| `sed` | `--posix`、`-b`、`--follow-symlinks` | あり | 受け付けるだけ |
| `sed` | 正規表現の`` \` ``と`\'` (バッファの先頭と末尾) | あり | なし |
| `sed` | 文字の単位 | ロケールに従う | 常にUTF-8。`.`と`y`がハングル1文字を扱う |
| `sed` | `l`が表記するASCII外の文字 | ロケールによって文字そのままか8進数 | 常に8進数 (`\355\225\234`) |
| `sed` | `-i`が使う一時ファイル | 同じフォルダーの`sedXXXXXX` | 同じ。権限と所有者は引き継がない |
| `sed` | `-i`で読み取り専用ファイルを修正 | フォルダーに書き込めればできる | Windowsが名前の変更を妨げると失敗する |
| `sed` | `w /dev/stdout`、`w /dev/stderr` | あり | 同じ |
| `sed` | 部分式の範囲 | POSIXの規則 | 全体の一致は最長、部分式はバックトラックの順序。`s/\(a*\)*/\1/`のようなまれな形でだけ異なる |

### awk

基準はGNU Awk(gawk) 5.4.1である。8スイート(数百種類のプログラム)の出力、エラー文言、終了ステータスが同じである。

| ツール | 項目 | GNU | zacosh |
|---|---|---|---|
| `awk` | `rand()`の数列 | glibcの`random()` | 別の乱数生成器。同じシードでも値が異なる (`srand()`が返す値は同じ) |
| `awk` | `print \| "コマンド"`の実行時点 | コマンドがすぐに始まりawkと一緒に動く | 書き込んだものを溜めておき、`close()`または終了時に一度に実行する。出力の順序はgawkと同じになるよう合わせたが、終了しないawkの出力をコマンドがリアルタイムで受け取ることはできない |
| `awk` | `"コマンド" \| getline` | 1行ずつ読み込む | コマンドを最後まで実行した後にその出力を読む。結果は同じ |
| `awk` | `system()`、パイプのコマンドを読むシェル | `/bin/sh` | zacosh自身。別のシェルを起動しない |
| `awk` | `\|&` (双方向パイプ)、`/inet/…`のネットワーク | あり | なし |
| `awk` | `@include`、`@load`、`@namespace`、間接呼び出し`@f()` | あり | なし |
| `awk` | `switch`、多次元の配列の配列(`a[1][2]`)、`FPAT`、`FIELDWIDTHS`、`--csv` | あり | なし |
| `awk` | `IGNORECASE`、`BINMODE`、`LINT`、`TEXTDOMAIN`、`ERRNO`、`SYMTAB`、`FUNCTAB` | あり | 変数は受け付けるが何もしない |
| `awk` | `PROCINFO` | 複数の項目 | `version`(`5.4.1`)と`FS`だけがある。`PROCINFO["sorted_in"]`は効かない |
| `awk` | `for (k in a)`の順序 | ハッシュの順序 (決まっていない) | 挿入した順序 |
| `awk` | `-M`(大きな数)、`-d`、`-D`、`-p`、`-o`、`-l`、`-i`、`-E`、`-L`、`-g`、`-I`、`-k` | あり | なし。使用法を表示して終了する |
| `awk` | `-b`、`-c`、`-P`、`-r`、`-S`、`-t`、`-n`、`-N`、`-O`、`-s` | あり | 受け付けるだけ |
| `awk` | 使用法 (`--help`、引数なしで実行) | gawkのオプション一覧 | 同じ文章を表示する。その中のオプションのうち上に記したものはない |
| `awk` | `--version` | `GNU Awk 5.4.1, API …` | `GNU Awk 5.4.1 compatible (zacosh awk バージョン)` |
| `awk` | 文字の単位 | ロケールに従う | 常にUTF-8。`length`、`substr`、`index`、`match`が文字で数える |
| `awk` | UTF-8でない入力 | バイトそのまま | 壊れたバイトはU+FFFDに置き換わる |
| `awk` | 開けなかった入力ファイル | 致命的エラー、終了ステータス2 | 同じ。`BEGINFILE`で`ERRNO`に渡すことはない |
| `awk` | 関数呼び出しの深さ | メモリが許す限り | スタックを24MiB使うと(数千段)エラーを出す |
| `awk` | 実行中の警告とエラーに付く行番号 | その式がある行 | その式を含む文が始まる行 |
| `awk` | 速度 | バイトコードの実行 | レコードの処理は1.0~1.7倍、計算だけをするループは約2倍の時間がかかる。正規表現の一致と`gsub`、`substr`はより速い |

## Git Bashと異なる箇所

Git for WindowsのツールがLinuxと異なる動作をするため、zacoshがGit Bashと違って見える箇所である。zacoshはLinux側と同じである。

| 項目 | Git Bash | zacosh (Linuxと同じ) |
|---|---|---|
| 知らない長いオプション | `unknown option -- bogus` | `unrecognized option '--bogus'` |
| `ls -l`のグループ | 数字 (`197121`) | 名前 |
| ホームと一時フォルダー | `/c/Users/ユーザー`、`/tmp`(Gitのインストールフォルダーの下) | `/home/ユーザー`(シェルのルートフォルダーの中)、`/tmp`(`%TEMP%`) |
| `/usr/bin`、`/bin` | Gitのインストールフォルダーのツール | zacoshのツールフォルダー |
| `env -i 名前=値 env` | `env`を見つけられない | できる |
| `ln -s` | 権限がなければファイルをコピーしておく | シェルとそのツール、Linuxプログラムにリンクとして見えるものを作る。存在しないリンク先でもよい |
| `"`、タブを含むファイル名 | 別の文字に置き換えて保存する | Windowsが受け付けない名前なので失敗する |
| `cat -z`など存在しないオプションの文言 | MSYSの文言 | glibcの文言 |

## シェル側で判明したこと

ツールを比較している途中で修正したシェルの動作である。

- `printf '-5\n'`: bashは`-`で始まる書式をオプションと見なしてエラーを出す。zacoshも同じになるよう修正した。`printf -- '-5\n'`と書く。
- コンソールで`cat`、`read`が入力を待っているときにCtrl+Cがすぐに効かなかったのを修正した。
- `kill -- -1` は「Operation not permitted」で拒む。bash では、そのユーザーがシグナルを送れるすべてのプロセスに送るものなので、ここでは一度の誤りでログイン中のユーザーのすべての Linux プログラムが終わってしまう。
- `mv --no-preserve-root` と、システムフォルダのファイルを `rm` と `mv` が拒むことは GNU にはない。

### md5sum, sha1sum, sha224sum, sha256sum, sha384sum, sha512sum, base64, cmp, mktemp

| 項目 | GNU (Git Bash) | zacosh | 理由 |
|---|---|---|---|
| ハッシュ行の読み取りモード表示 | Git Bashは`ハッシュ *名前` (MSYSだけがそうである) | `ハッシュ  名前` (空白2つ) | Linuxの出力に従う。`-b`を指定すると`*`を書く。 |
| 合う行がないとき | 8.32: `no properly formatted MD5 checksum lines found` | `no properly formatted checksum lines found` | coreutils 9の文言に従う。 |
| Windowsが受け付けない名前を読むとき (改行、`?`など) | `No such file or directory` | 同じ | Windowsの「無効な名前」エラーを、読み取りでは「存在しない」に変えて知らせる。 |
| `mktemp`の名前の文字 | 英字と数字の62種類 | 同じ。ただしWindowsは大文字と小文字を区別しないため、重複しうる名前の数が少ない | 重複したら別の名前で作り直す(1000回まで)。ファイルは「存在しないときだけ作成」で開く。 |
| `mktemp`が作ったものの権限 | ファイル`0600`、ディレクトリ`0700` | Windowsの継承された権限 | ユーザーの一時フォルダーは本人だけが使うようになっている。T8で再度確認する。 |

### shuf, truncate

| ツール | 項目 | GNU (Linux) | zacosh |
|---|---|---|---|
| `shuf` | 同じ`--random-source`のときの順序 | — | 8.32と同じ。`-n`、`-r`、`-i`を指定しても、パイプから読んでも同じである。オプションがなければWindowsの乱数生成器を使う |
| `shuf` | `-o`のファイルを開けないとき | 2行: 理由と、続けて`write error` | 理由の行だけ |
| `truncate` | 大きくなったファイル | 増えた部分は場所を取らない | 同じ: スパースファイルにする。スパースファイルのないファイルシステム(FAT)ではWindowsが0で埋める |
| `truncate` | `-o`のブロック1つ | ファイルシステムのブロックサイズ | 常に4096 |

### install

| 項目 | GNU (Linux) | zacosh |
|---|---|---|
| コピー元を読めず、コピー先があるとき | エラーが出る時点でコピー先はすでに削除されている (`-b`なら名前が変わっている) | コピー元を先に確かめる。コピー先はそのまま残る |
| リンクを自分自身へ (`install l l`) | リンクを削除してからコピーに失敗する | `'l' and 'l' are the same file`と知らせ、リンクは残る |
| `--backup=numbered`で次の番号が見えないまま使われているとき (書けるが読めないフォルダー、直前に別のプログラムが使った番号) | 8.32は同じ番号を際限なく試し続ける | 空いている次の番号を使う。使用済みの番号が10,000個続くとエラーになり、コピー先はそのまま残る |
| 大文字と小文字だけが違う名前の番号付きバックアップ (`prog`に対する`PROG.~1~`) | 別のファイルのバックアップ | `prog`のバックアップとして数える。Windowsは2つの名前を同じものとみなす |
| バックアップの後でコピーに失敗し、その間に別のプログラムがそこへファイルを置いたとき | バックアップの名前を変えてそのファイルを上書きする | 両方とも残る: `cannot un-backup 't': File exists; the old file stays in 't.~1~'` |
| 1つのファイルのWindowsの短い名前と長い名前 (`install 'ALONGF~1.TXT' 'a long file name.txt'`) | — | ほかにハードリンクがあるファイルでも`are the same file` |
| 名前が`-`で始まるコピー先への`-s` | 8.32は名前をそのまま渡し、`strip`がオプションとして読む | 後の版と同じく`./-名前`を渡す |
| `-d`がディレクトリを作れないとき | `cannot change permissions of 'x': No such file or directory`となる場合がある | 常に`cannot create directory 'x'`とその理由 |
| `-Z`、`--context`、`--preserve-context` | SELinuxコンテキストを設定する | SELinuxはない。受け付けて、そのようなシステムでGNUが出す警告を出す |
| システムフォルダー(Windows、Program Filesなど)にすでにあるコピー先 | 置き換える | `-b`を指定しても拒否する。新しいファイルは置ける |
| コピー元のほかのデータストリーム | — | `cp`と同じく一緒にコピーする |

### od

GNU odと出力が同じである。異なる点はない。`--traditional`の古いアドレス表記(`+10.`)は受け付けない。

### stat, chmod, du, df

WindowsにはUnixの権限と所有者がないため、次の値を作り出すか近似する。`ls -l`が表示するものと同じである。inode番号、リンク数、時刻(`Change`も)は実際の値で、Linuxプログラムが見るものと同じである。

| 対象 | GNU (Linux) | zacosh | 理由 |
|---|---|---|---|
| 権限 | ファイルシステムに記録された9ビット | 読み取り専用でなければ`0644`、読み取り専用なら`0444`。ディレクトリと実行ファイル(`PATHEXT`の拡張子)は`0755`/`0555` | Windowsが残すのは読み取り専用属性だけである |
| `chmod` | すべてのビットを変更する | 所有者の書き込み権限(`u+w`、`u-w`)だけが実際に変わる。残りは受け付けて成功で終了する。`-v`は変わったはずの値を書く。他人のファイルならLinuxのように`Operation not permitted`で拒否する | `chmod +x script.sh`を含むスクリプトがそのまま動かなければならない |
| ディレクトリの`chmod -w` | ディレクトリにファイルを作れない | 何も変更しない | Windowsではディレクトリの読み取り専用属性は意味が異なる |
| 所有者、グループ | ファイルごとに記録されたアカウント | パスで決める: 自分のホームとその下、`/tmp`の中のもの、ドライブ(`/c/…`)はユーザー(名前は`USERNAME`、番号1000)。それ以外の`/usr`、`/etc`、`/var`、`/opt`などは`root`(0) | 下の「ユーザーと権限、sudo」の節 |
| 決められた権限 | | `/`は`0555`、`/root`は`0550`、`/tmp`と`/var/tmp`は`1777`、自分のホームは`0700`、`/etc/shadow`は`0000`、`/etc/sudoers`は`0440` | Red Hatの値である |
| デバイス (`%d`、`%D`) | デバイス番号 | ドライブ文字から作った番号 (`C:`は`802`) | |
| `Birth`の時刻 | ファイルシステムが返せば表示する | 作成時刻を常に表示する | |
| `IO Block` (`%o`) | ファイルシステムの値 | 4096 | |
| `stat -f` | ファイルシステムの種類とinode数 | Windowsのボリュームは`ext2/ext3`、`/dev`は`tmpfs`、`/proc`は`proc`。Linuxプログラムが見るものと同じである。inode数は作り出した値 | Windowsはファイルをいくつまで作れるかを教えない |
| `du`、`ls -s`、`%b`のサイズ | ファイルシステムが割り当てたブロック | ファイルサイズを4096バイト単位に切り上げた値。Linuxのファイルシステムや、ここで動くLinuxプログラムの数え方と同じである。ディレクトリは4096バイト、リンクは0。穴のあるファイルは実際に占める分だけを数える | |
| `df`のファイルシステム | マウントされているデバイス | `/proc/self/mountinfo`の表。Linuxプログラムが見るものと同じである。ドライブの名前は`C:`で、`/`に1回だけ出る。ほかの場所(`/tmp`、`/c`)は`df -a`が表示する。`df C:`も使える | `df`は名前に`:`があると別のコンピューターのものと見なすため、`df -l`にはドライブが出ない |
| `df -i` | inode数 | `stat -f`と同じ、作り出した数 | |

### diff

GNU diffutils 3.12と比較した。差分を探す手順(紛らわしい行の間引き、ミドルスネークの探索、変更区間のシフト)を同じにしたため、答えが複数あるときも同じものを選ぶ。ランダムに作ったファイル900組を4種類のオプションで比較し、出力がすべて同じだった。

| 対象 | GNU | zacosh | 理由 |
|---|---|---|---|
| 並べて表示 (`-y`、`-W`、`--left-column`、`--suppress-common-lines`) | ある | ない | スクリプトではほとんど使わない |
| `-D`、`--line-format`、`--*-group-format` | ある | ない | |
| `-F 正規表現`、`-I 正規表現` | ある | ない。`-p`はある | |
| `-t`、`-T`、`--tabsize`、`--suppress-blank-empty`、`-l` | ある | ない | |
| `-X ファイル`、`-S ファイル`、`--from-file`、`--to-file`、`--ignore-file-name-case` | ある | ない。`-x パターン`はある | |
| `--color` | 色を付ける | 受け付けるだけで色を付けない | |
| `-d`、`-H`、`--binary`、`--no-dereference` | 動作を変える | 受け付けるだけ | 結果は既定の動作と同じ |
| 大文字と小文字の無視 (`-i`) | ロケールに従う | ASCII文字だけ | |
| ファイル時刻のナノ秒 | ファイルシステムの精度 | Windowsの100ナノ秒単位 | |

存在しないオプションを指定すると`unrecognized option`で終了する(終了ステータス2)。黙って無視することはない。

### 点検(T8)で決めたこと

| ツール | GNU | zacosh | 理由 |
|---|---|---|---|
| `sed -i` (読み取り専用ファイル) | ファイルを置き換える。Linuxではディレクトリに書き込めればできる | `cannot rename`で知らせ、終了ステータス4。元のファイルはそのままである | Windowsの読み取り専用属性を守る |
| `awk`の文字列 | メモリが許す限り | 文字列1つが1GiBを超えると`out of memory: string too long` | シェルが一緒に終了しないようにする |
| `sort`、`tac`、`join` | 大きな入力は一時ファイルに回すか、流して処理する | 入力をすべてメモリに載せる | メモリより大きい入力は扱えない |
| `expr` | 際限なく大きい数 | 128ビット。超えると`Numerical result out of range` | |

### uname, whoami, id, hostname, nproc

| 対象 | GNU (Linux) | zacosh | 理由 |
|---|---|---|---|
| `uname -s` | `Linux` | `MINGW64_NT-10.0-ビルド番号` | Git Bashと同じ形である。インストールスクリプトは`MINGW*`を見てWindows用の経路を選ぶ。`Linux`と答えるとWindowsでは使えない経路を選ぶ |
| `uname -o` | `GNU/Linux` | `Msys` | 上と同じ |
| `uname -r`、`-v` | カーネルのバージョン | zacoshのバージョン (`0.1.0-zacosh.x86_64`、`zacosh 0.1.0`) | |
| `uname -p`、`-i` | プロセッサの種類 | `unknown` | GNUも分からなければこう答える |
| `id`、`whoami` | アカウントの番号とグループ | ユーザーは`uid=1000(名前) gid=1000(名前) groups=1000(名前),10(wheel)`、`sudo`の下では`uid=0(root) gid=0(root) groups=0(root)` | ユーザーはシェルを使う人と`root`の2人だけである。名前は`USERNAME`である |
| `id 他のユーザー` | そのユーザーの番号 | `root`と自分の名前だけを知っている。それ以外は`no such user` | |
| `hostname 新しい名前` | 名前を変更する | 拒否する | Windowsを変更しない |
| `hostname -i`、`-d`、`-A`など | ある | ない。`-s`と`-f`だけがある | |
| `nproc` | このプロセスが使えるプロセッサ数 | 同じ (`OMP_NUM_THREADS`、`OMP_THREAD_LIMIT`にも従う) | |

Linuxプログラム(T9)が問い合わせる`uname`は、これと違って`Linux`と答える。そのプログラムはLinuxの上にいると認識しなければならないからである。Linuxプログラム(Linux用の`bash`、`make`など)が`uname`ツールを呼ぶときも同じである: `Linux`、`6.6.0-zacosh`、`GNU/Linux`と答える(トランスレーターが子に`ZACOSH_CALLER=linux`を渡して知らせる)。`configure`がこの答えでビルド対象を決めるからである。zacoshが直接読むスクリプトでLinux用のコンパイラーを使ってビルドするには、`./configure --build=x86_64-pc-linux-gnu`のように対象を指定する。

### date

| 対象 | GNU | zacosh | 理由 |
|---|---|---|---|
| タイムゾーン | `TZ`とシステムのタイムゾーンデータ | `TZ`がPOSIX形式(`UTC`、`EST5EDT`、`KST-9`)ならそれ。`America/New_York`や`EST5EDT`のような名前は、タイムゾーンデータがインストールされていれば(`dnf install tzdata`)そこから読み、夏時間にも従う。規則の書かれたPOSIXの文字列(`CET-1CEST,M3.5.0,M10.5.0/3`)は、データがなくてもその規則に従う。それ以外の場合と、データにない名前には、Windowsに設定されたタイムゾーンを使う(GNUはUTC)。 | Windowsにはそのような名前のデータがない。Git Bashから起動したシェルは`TZ=Asia/Seoul`を引き継ぐので、そこでUTCになると驚く |
| `-d`が読む文字列 | 非常に寛容である | 日付(`2024-03-05`、`20240305`、`Mar 5 2024`、`5 March 2024`)、時刻(`14:07:09`、`3pm`、`10:30 PM`)、タイムゾーン(`+0900`、`Z`、`UTC`、`EST`などいくつかの略称)、`@秒`、曜日(`monday`、`next friday`、`last sunday`)、相対表現(`tomorrow`、`3 days ago`、`+2 hours`、`next month`、`now - 30 minutes`) | スクリプトで使う形はGNUと同じ答えを出す |
| `時刻 - 3 hours` | タイムゾーン`-03:00`に1時間を足したものとして読む (広く知られた落とし穴である) | 3時間を引く | 書いた意味のとおりに読む |
| `-s`、時刻を与える引数 | 時計を変更する | 拒否する | Windowsを変更しない |
| `%Z` | タイムゾーンの略称 | Windowsのタイムゾーンから作った略称 (`KST`など) | |
| `--debug` | 読み取りの過程を表示する | 受け付けるだけ | |

### expr

GNU exprと同じである。数は128ビットまで計算する(GNUは際限なく大きい数を計算する)。正規表現は基本正規表現(BRE)であり、ロケールは見ない。

### timeout

| 対象 | GNU (Linux) | zacosh | 理由 |
|---|---|---|---|
| シグナル | 選んだシグナルをコマンドに送る | Windowsプログラムはどのシグナルでも強制終了する(終了ステータス128+シグナル)。Linuxプログラムとシェルに含まれるツールは、次の処理をする前に止まる | Windowsにはシグナルがない |
| 孫プロセス | 同じプロセスグループなら一緒に受け取る | コマンドが起動したプロセスをすべて一緒に終了する (ジョブオブジェクト) | |
| `-v`の通知 | シグナルを送るとき | コマンドが終了した後 | |
| `--foreground` | 端末の入力を渡す | 受け付けるだけ。常に端末を使える | |
| 終了ステータス | 124、125、126、127、137 | 同じ | |

### nohup

| 対象 | GNU (Linux) | zacosh | 理由 |
|---|---|---|---|
| プロセス | `nohup`がコマンドに置き換わる(`exec`)。`nohup コマンド &`の`$!`はそのコマンドである | `nohup`が残ってコマンドの終了を待つ。`$!`は`nohup`で、これもSIGHUPを無視する。ほかのシグナルを送るとコマンドも一緒に終わる | Windowsには`exec`がない |
| コマンド | プログラム | プログラムかシェルに入っているツール。関数とエイリアスはGNUと同じく受け付けない | |
| Windowsプログラム | SIGHUPを無視する | ターミナルやシェルが終わるときの切断と、それを起動したシェルが送った`kill -HUP`には生き残る。ほかから送ったシグナルには終わる | Windowsプログラムにはシグナルがない |

### time

シェルの予約語`time`(パイプラインの前)はbashと同じである。`env time`、`command time`のようにプログラムとして呼ばれたときは、GNU timeの形式で知らせる。メモリと入出力の回数は計測せず0と書く。`-p`だけがあり、`-f`、`-o`、`-v`はない。

### ps

Linuxのprocpsに似せて作ったツールである。GNUのものではなく、Windowsで分かることだけを埋める。

| 対象 | procps (Linux) | zacosh |
|---|---|---|
| 選択 | 非常に多い | オプションなしではこの端末(コンソール)のプロセス、`-e` `-A` `-a` `-x`と`ax`はすべて、`-p リスト`、`-u ユーザー` |
| 形式 | 非常に多い | 既定、`-f`、`aux`(`u`)、`-o 列`。列は`pid ppid comm args cmd command user uid tty time stime start rss vsz pcpu pmem stat` |
| `CMD`、`COMMAND` | コマンドライン全体 | 実行ファイルのパス(`/c/…`の形)。他のプロセスの引数は表示しない |
| `USER` | アカウント名 | 開けるプロセスはこのユーザー、開けないものは`SYSTEM` |
| `TTY` | 端末名 | 同じコンソールなら`pts/0`、そうでなければ`?` |
| `STAT` | プロセスの状態 | 常に`S` |
| `VSZ`、`RSS` | 仮想メモリ、常駐メモリ | 確保したメモリ(コミット)、ワーキングセット |
| シェルの中のサブシェルとツール | プロセスごとに1行 | `zacosh`の1行。スレッドで動くからである |
| プロセスID | LinuxのPID | WindowsのPID。`kill`が受け付ける番号と同じ |

### rpm

`rpm`はGNUツールではなく、RedHat系のパッケージマネージャーである。シェルの中でLinuxパッケージを使うために自前で実装した。Linuxのrpm 4.16(RHEL 9)と次の点が異なる。

- ファイルをシェルのルートフォルダー(`/`が指す場所、既定値`%LOCALAPPDATA%\zacosh\root`)の中にだけ書く。Windowsの他の場所には触れない。`/tmp`とドライブを指すファイルはスキップする。
- シェルに含まれるツールと同じ名前のプログラム(`/usr/bin/ls`、`/usr/bin/which`など)はインストールしない。その名前はシェルのツールが担当する。パッケージが必要とする`/bin/sh`、`/usr/bin/bash`とシェルのツールは、あるものとして扱う。
- `/bin`、`/sbin`、`/lib`、`/lib64`はLinuxディストリビューションのように`/usr`の下を指す。リンクではなく、シェルがパスを変換する。
- インストールスクリプト(`%pre`、`%post`、`%preun`、`%postun`)はzacoshが実行する。Linuxのrpmと異なる点: `%post`はパッケージごとにすぐではなく、すべてのパッケージを展開した後に順に実行する。失敗しても警告するだけで、インストールはそのままにする(`%pre`が失敗しても同じ)。rpmに内蔵されたLuaで書かれたスクリプト(`-p <lua>`、glibcなど)とトリガー(`%triggerin`、`%posttrans`)はスキップする。スクリプト1つにつき2分の制限がある。`--noscripts`で無効にする。
- `rpm -i`は`/etc/pki/rpm-gpg`にある鍵で署名(GPG)を検査する: 署名が違えばインストールせず、鍵がなければ`NOKEY`の警告だけ出してインストールする(rpmと同じ)。`--nosignature`で飛ばす。SHA-1による署名は受け入れない。内容全体のハッシュは展開する前に、ファイルごとのハッシュは展開しながら検査する。`-qi`に`Signature`の行がなく、`--import`、`-K`がない。
- 依存関係は名前だけを見る。バージョン条件(`>= 1.2`)は見ない。
- 内容をzstd、xz、gzipで圧縮したパッケージをインストールする。bzip2とlzmaで圧縮した非常に古いパッケージはできない。
- シンボリックリンクを作る権限がなければ(Windowsの開発者モードがオフのとき)、パッケージのリンクをZacoShellの台帳に記録する。シェルとそのツール、Linuxプログラムにはリンクとして見え、Windowsプログラムにはその場所に置いたハードリンクかコピー、ジャンクションが見える。
- 所有者と権限ビットは記録するだけで、ファイルには適用しない。デバイスファイルは作らない。
- インストールの記録はrpmのデータベース形式ではなく、パッケージヘッダーをそのまま`/var/lib/rpm/zacosh`に置く。`-qa`は名前順に表示する。
- `--version`は`rpm (zacosh) バージョン`を表示する。
- インストールと削除(`-i`、`-U`、`-e`)は`root`だけが行う。一般ユーザーにはLinuxのように`error: can't create transaction lock on /var/lib/rpm/.rpm.lock (Permission denied)`と答える。照会(`-q`)は誰でもできる。

### dnf, yum

`dnf`も自前で実装した。`yum`は同じツールの別名である。Linuxのdnf 4(RHEL 9)と次の点が異なる。

- コマンドは`install` `remove` `upgrade` `list` `info` `search` `provides` `repolist` `makecache` `clean` `group`だけがある。モジュール、履歴(`history`)、プラグインはない。
- `root`でなければならない操作(`install`、`upgrade`、`remove`、`group install`・`remove`・`mark`)を一般ユーザーで行うと、Linuxと同じ文言で拒否する: `Error: This command has to be run with superuser privileges (under the root user on most systems).` 前に`sudo`を付ける。検索と一覧は誰でもできる。このときダウンロードしたメタデータは、Linuxのように`/var/cache/dnf`ではなく`/var/tmp/dnf-ユーザー`に置く。
- グループ: `group list`(`--hidden`、`--installed`、`--available`、`--ids`、または単語`hidden` `installed` `available` `ids`)、`group info`、`group summary`、`group install`(`--with-optional`)、`group remove`、`group upgrade`、`group mark install`・`remove`、旧名`groupinstall` `groupremove` `grouplist` `groupinfo` `groupupdate`、そして`install @グループ`と`install @^環境`。名前はID(`development`)と表示名(`"Development Tools"`)のどちらでも、大文字と小文字を区別せず、`*`でも探せる。Linuxのdnfと異なる点: グループの名前と説明は常に英語である(翻訳は読まない)。条件付きパッケージ(他のパッケージがあるときだけ入れるもの)は、そのパッケージがすでにインストールされているときだけ入れる。同じインストールで一緒に入る場合は見ない。インストールしたグループはdnfの履歴データベースではなく`/var/lib/dnf/zacosh-groups`に記録する。`group remove`はそのグループが新しくインストールしたパッケージだけを削除し、一緒に入った依存パッケージは残す(`autoremove`がない)。グループをインストールする前からあったパッケージは削除しない。
- リポジトリ設定(`/etc/yum.repos.d/*.repo`)では`name`、`baseurl`、`mirrorlist`、`metalink`、`enabled`だけを見る。変数は`$releasever`(既定`9`、`--releasever`で変更する)、`$basearch`(`x86_64`)、`$contentdir`、`$sigcontentdir`、`$rltype`を埋める。
- ミラーリストからhttpsのアドレスを書かれた順に試し、応答しないか拒否するミラーはスキップする。最も速いミラーを計測することはしない。
- パッケージ署名(GPG): リポジトリ設定に`gpgcheck=1`があれば、ダウンロードしたパッケージごとにヘッダーの署名を`gpgkey`の鍵で検証し、1つでも合わなければ何もインストールしない(`Error: GPG check FAILED`)。`--nogpgcheck`で無効にする。Linuxのdnfと異なる点: 鍵をrpmデータベースに入れず、そのたびに`gpgkey`から読む(取得した鍵は`/var/cache/dnf/リポジトリ/keys`に置く)。鍵を取り込むかどうかは尋ねない。RSA鍵とSHA-256(またはSHA-1)の署名だけを理解する。他のアルゴリズム(Ed25519、耐量子署名)による署名は`unsupported signature`で拒否する。リポジトリメタデータ(`repomd.xml`)の署名(`repo_gpgcheck`)は見ない。メタデータはTLSで取得し、パッケージはメタデータのSHA-256とも照合する。
- メタデータがgzip、zstd、xzで圧縮されたリポジトリを使える(EPEL 9はxzである)。bzip2はできない。
- 弱い依存関係(`Recommends`、`Suggests`)はインストールしない。`Conflicts`と`Obsoletes`は見ない。モジュールに属するパッケージは一覧から除く。
- 依存関係を満たすパッケージが複数あれば、名前が同じもの、先にあるリポジトリ、短い名前の順で選ぶ。dnfのソルバー(libsolv)と選ぶものが異なることがある。言語パックは`glibc-minimal-langpack`を選ぶ。
- アーキテクチャは`x86_64`と`noarch`だけを見る。
- ダウンロードしたメタデータは48時間後に取得し直す(`metadata_expire`の設定は見ない)。読み込みの速い独自形式で`/var/cache/dnf/リポジトリ/packages.cache`に置く。
- 出力の表と進捗表示はdnfに似せたが、列幅と速度表示は同じではない。スクリプトは終了ステータスと`rpm -q`で確認するのが安全である。
- インストールは`rpm`ツールが行うため、rpmの節の違いがそのまま当てはまる。

### ユーザーと権限、sudo

Red Hat Enterprise Linux 9と同じになるように作った。アカウントは`/etc/passwd`・`/etc/group`・`/etc/shadow`に、ルールは`/etc/sudoers`と`/etc/sudoers.d`にあり、ファイルごとに所有者・グループ・権限ビットが記録されていて(`chown`、`chgrp`、`chmod`)、`sudo`はパスワードを尋ねて`root`でコマンドを実行する(`root`はシェルの中でだけ`root`である。下の表)。`useradd`・`usermod`・`userdel`・`groupadd`・`groupmod`・`groupdel`・`gpasswd`・`passwd`・`chsh`・`su`・`visudo`・`getent`・`groups`がある。`sudo`はWindowsに含まれる`sudo.exe`ではなく、zacoshのものである。

同じもの: `wheel`グループが`sudo`を使う。パスワードは5分間、端末ごとに記憶する(`-k`、`-K`、`-v`)。3回間違えると`3 incorrect password attempts`。`env_reset`・`env_keep`・`secure_path`(`/sbin:/bin:/usr/sbin:/usr/bin`)・`always_set_home`、`NOPASSWD:`・エイリアス・`#includedir`・`!コマンド`、`sudo -l`の出力、初めて使うときの案内文、`/etc/shadow`の`$6$` (SHA-512) ハッシュ、権限の検査(祖先ディレクトリの検索権限、所有者・グループ・その他、スティッキービット、setgidディレクトリ、`umask`)。

残る違いは次のとおりである。

| 対象 | Linux (RHEL 9) | zacosh | 理由 |
|---|---|---|---|
| `root` になる道 | `sudo` は setuid プログラムである | `sudo`(または `su`、`passwd`)はパスワードと `/etc/sudoers` の規則だけを確かめる。Windows の昇格確認(UAC)は出ず、`root` は zacosh と Linux プログラムの中でだけ `root` である。`sudo` でも Windows の管理者だけが変えられる場所(`C:\Program Files` など)は変えられない | Windows には setuid がない。0.1.12 までは昇格したヘルパーで本物の管理者権限を得ていたが、`sudo` のたびに Windows の確認を通るのは Linux らしくないので 0.1.14 で外した |
| 最初のパスワード | インストール時に決める | パスワードのないアカウント(`/etc/shadow`の`!!`)で初めて`sudo`を使うと、その場で新しいパスワードを2回入力させる | インストールの過程にパスワードを尋ねる段階がない。Windowsアカウントのパスワードは使わない |
| ユーザー間の境界 | カーネルがアカウントごとに分ける | Windows から見ると `root` も、`useradd` で作ったアカウントも、シェルを使う人も一人である。互いのファイルは zacosh と Linux プログラムの中でだけ守られる(エクスプローラーや Windows プログラムは変えられる) | Windows アカウントを作らず、昇格もしない |
| `sudo -u 他の人` | その人の権限に下がる | その人として見え、zacosh の検査もその人が基準である。プロセスの Windows 権限はそのままである | 上と同じ |
| システムフォルダーを守る | カーネル | zacosh と Linux プログラムが規則どおりに止める(`/etc`、`/usr` は `root` だけが変える)。エクスプローラーと Windows プログラムはルートフォルダー(`%LOCALAPPDATA%\zacosh\root`)を変えられ、`/etc/shadow` も読める | ルートフォルダーはそのユーザーの普通のフォルダーである |
| 0.1.12 までがロックしたルートフォルダー | | 以前の版は最初の `sudo` でルートフォルダーの所有者を Administrators に変えてロックした。そのようなフォルダーに出会うと、シェルの起動時(または `sudo` の時)にロックを解く。この時だけ Windows の昇格確認が一度出る(`an earlier version locked the system folders for sudo; ...`)。解いた後は二度と出ない | ロックされたフォルダーではシェルがホーム(`/home/名前`)を作れなかった |
| `ZACOSH_ROOT` で決めた別のルートフォルダー | | 既定のルートフォルダーと同じに動く。Windows、Program Files、ProgramDataの中に置くと、そのフォルダーのほかの部分と同じく保護される | |
| ホーム | `/home/名前` | 同じ。シェルを使う人のホームも、`useradd`で作ったアカウントのホームと同じく、ルートフォルダーの中の`home/名前`にある普通のフォルダーである。Windowsのユーザーフォルダーは`/c/Users/名前`として見え、Windowsプログラムにはそのフォルダーを`HOME`として知らせる | シェルとLinuxプログラムがホームに作るファイルがWindowsのユーザーフォルダーにたまらない |
| `sudo`が残す環境 | `env_keep`に含まれるものだけ | それに加えて、Windowsが必要とする変数(`SystemRoot`、`TEMP`、`USERPROFILE`、`USERNAME`、`LOCALAPPDATA`など)と`ZACOSH_*`を常に残す | なければWindowsプログラムとzacoshが動かない |
| `sudo`の`PATH` | `secure_path` | 同じ。そのため`sudo`の下では、Windowsの`PATH`にあったプログラム(`notepad`、`git.exe`など)を名前だけでは見つけられない。パスで呼ぶか、`sudo env "PATH=$PATH" コマンド`、または`/etc/sudoers`の`secure_path`を修正する | Red Hatと同じにした |
| 所有者を記録する場所 | ファイルシステム | NTFSの拡張属性(`$LXUID`、`$LXGID`、`$LXMOD`; WSLと同じ名前)。NTFSでない場所(FAT、ネットワークドライブ)と属性のないファイルはパスで決める: ドライブとホームはユーザーのもの、ルートフォルダーは`root`のもの | |
| 実行権限 | 権限ビット | 権限が記録されたファイルだけビットを見る。記録されていないファイル(Windowsで作ったもの)は種類で決める | Windowsのファイルには実行ビットがない |
| ドライブ(`/c/Windows`など) | | zacoshのルールに加えて、Windowsの権限がそのまま適用される。`sudo`でもWindowsの管理者だけが変えられる場所は変えられない。ルートフォルダーをドライブ形式(`/c/…/zacosh/root/etc`)や別の大文字小文字(`/Etc`)で書いても同じルールが適用される | `sudo`は昇格しない |
| Windowsが受け付けるほかの書き方のパス (`//?/C:/…`、`//localhost/c$/…`、`ファイル::$DATA`) | | `/c/…`と書いたときと同じく、途中のすべてのフォルダーの権限を確かめる。どのフォルダーか分からない名前(`//?/Volume{…}/…`、`//./PhysicalDrive0`)は`root`だけが使える | |
| 管理者権限で起動したzacosh | | 最初から`root`である(プロンプト`#`)。この時だけWindowsの管理者領域も変えられる | Linuxで`root`としてログインしたのと同じ |
| `sudo -g グループ` | そのグループで実行 | ルールを確認するだけで、グループは変更しない | |
| `usermod -u`、`groupmod -g` | ホームのファイルの番号も変更する | アカウントファイルだけを修正する。その後の`userdel -r`は、ホームがそのユーザーのものではない(`not owned by`)として残す。`-f`を付ければ削除する | |
| ホームがシステムフォルダーか、その中か、それを含むフォルダーのときの`userdel -r`、`usermod -m`、`useradd -m` | 制限なし | 終了ステータス12で拒否する。`-f`を付けても同じである。`userdel`はアカウントを削除し、`usermod`と`useradd`は何も変えない。対象のフォルダーは上の「システムフォルダーへのリンク」を参照 | 間違えてWindowsのフォルダーを空にしたり移動したりするおそれがある |
| `/etc/gshadow`、グループパスワード(`newgrp`、`gpasswd`のパスワード) | ある | ない。`gpasswd`は`-a`、`-d`、`-M`だけ | |
| Windowsプログラムの名前 | 該当なし | その名前のファイルがなく、名前に点がなければ、Linuxプログラム(bash、zsh、`make`など)はWindowsプログラムを拡張子なしの名前やパスで実行する (`notepad` → `notepad.exe`)。ファイルがあるかを尋ねるときや読むときは、そのプログラムの`PATH`にあるWindowsフォルダーの直下を指す場合だけ`.exe`で答える。プログラムが実行中に`PATH`を変えたとき(Pythonの`venv`を有効にしたときなど)も同じである。`/`を含むパスを実行できるかを尋ねると(`[ -x "$JAVA_HOME/bin/java" ]`、gitが`.git/hooks/pre-commit`を見るとき)、どのフォルダーでも`.exe`で答える。それ以外では、隣に`f.exe`があっても、ない`f`はないものであり、`make`が作るものはどのフォルダーでもあるがままに見える。そのため、`PATH`にないフォルダーの完全なパスを`command -v`に渡すときと、`root`で動くzshの`[ -x … ]`では`.exe`を付ける必要がある。フォルダーの一覧には`.exe`の付いた名前がそのまま出る | Linuxのシェルはファイルがあるかを尋ねてコマンドを探す。作業するフォルダーでもそう答えると、`make`が何も作らない |
| Windowsプログラムに渡すパス | 該当なし | Linuxプログラム(zshなど)がWindowsプログラムを起動するときも、シェルと同じく引数と環境変数の仮想パスをWindowsのパスに変える (`notepad ~/.zshrc`)。`MSYS_NO_PATHCONV=1`か`ZACOSH_NO_PATHCONV=1`なら変えない。シェルのツールにはそのまま渡す | Windowsプログラムは`/home/…`を知らない |
| `tar` | GNU tar | パッケージを入れるまでは、Windows に入っている `tar.exe`(bsdtar)が動く。このプログラムは、末尾に `/` を付けたフォルダを読めない(`tar czf x.tar.gz ./フォルダ/` → `Couldn't visit directory`、PowerShell でも同じ)。`/` を外すか、`sudo dnf install tar` で GNU tar を入れる | Windows のプログラムであり、シェルはその引数を書き換えない |
| タイムゾーン | `/etc/localtime` | ルートにそのファイルがなければ、Windows のタイムゾーン(夏時間の規則を含む)から作ったものを Linux プログラムに見せる。`TZ` を設定すればそれに従う。年ごとに日付が違う形で書かれたタイムゾーンは、今の時差だけに従う | Linux プログラムが時刻を UTC で表示しないようにする |
| 無視するシグナルの引き継ぎ | `exec` のあとも無視される | 環境変数 `ZACOSH_SIGIGN` で伝える。シェル、同梱のツール、Linux プログラムが従う(`nohup コマンド &`、`trap '' HUP; コマンド &`)。Linux プログラムにはこの変数は見えない。Windows のプログラムは自分では従えない: 起動したシェルや Linux プログラムが送ったシグナルは、起動した側が代わりに無視するが、ほかから送られたシグナルでは終わる。ターミナルの Ctrl+C は、`SIGINT` を無視していても Windows のプログラムにそのまま届く | Windows にはシグナルも、引き継ぐ設定もない |
| Linux プログラムが Windows プログラムに送るシグナル | 同じユーザーのプロセスならどこへでも送れる | 自分の子にだけ送る。自分が起動していない Windows プログラムやシェルに入っているツールには、`kill` が「No such process」と答える | Linux プログラムは自分が起動したプロセスしか知らない。他人の Windows プログラムを番号だけで終わらせるのは当て推量である。ZacoShell の `kill` か `taskkill` を使う |
| バックグラウンドジョブとシェルの終わり | シェルは待たずに終わり、ジョブは動き続ける | 同じである。バックグラウンドにしたコマンド一つ(`sleep 100 &`)は別のプロセスである。グループ、サブシェル、リスト、パイプライン、関数(`{ a; b; } &`、`関数 &`)は、シェルの状態(変数、関数、オプション、トラップ、開いている fd)を受け取った新しいシェルのプロセスが動かし、ジョブ一つにつき約 6ms かかる。コマンド置換は、ほかの場所に書くジョブを待たない(`pid=$(サーバー > ログ 2>&1 & echo $!)`) | Windows には `fork` がないので、状態をまとめて新しいプロセスに渡す |
| ログインシェル (`chsh`) | ログインすると`/etc/passwd`に書かれたシェルが起動する | zacoshがターミナルのいちばん外側のシェルとして起動し、アカウントのシェルがbashでもshでもなければ、そのシェルを起動して一緒に終わる。`ZACOSH_LOGIN_SHELL=0`ならzacoshのままで(例: `cmd /c "set ZACOSH_LOGIN_SHELL=0&& zacosh"`)、そのシェルがないときも同じ | ログインプログラムがなく、ターミナルは常にzacoshを起動する |
| `useradd`などの場所 | `/usr/sbin` | `/usr/bin` | ツールが1つのフォルダーにある |
| パスワードの品質検査 | `pwquality`(辞書を含む) | 8文字未満、ユーザー名を含むもの、1文字の繰り返しだけを拒否する (`root`が変更するときは警告だけ) | 辞書がない |
| `sudoedit`、`sudo -e`、PAM、SELinux、`sudo`のログ(`/var/log/secure`) | ある | ない | |
| 誰として動くかを伝える道 | カーネルがプロセスごとに知っている | 環境変数`ZACOSH_EUID`で子に伝える。シェルと`env`、`sudo`は`root`以外がこの値を決めることを許さないが、Windowsプログラム(`cmd /c "set ZACOSH_EUID=0&& sh"`)は決められる | Windowsにはプロセスごとのユーザー番号がない。境界はシェルの中でだけ守られる |
| Windowsに残すもの | | 0.1.12までにルートフォルダーをロックしたPCには、`HKLM\SOFTWARE\zacosh\Roots`に値が一つ残る。ロックを解くと空の値になり、アンインストールしても残る | 管理者だけが書ける場所なので、シェルは消せない |
| パスワードのないアカウント(`!!`) | ロックされたアカウント | 同じ。ただしシェルを使う人の最初のパスワードは最初の`sudo`で決める。それまでは、その人として動くどのプログラムでも先に決められる(`sudo -S`) | インストールにパスワードを尋ねる段階がない |
| `sudo 名前=値 コマンド` | `SETENV`が必要な変数がある | `ZACOSH_*`、`PATH`、`PATHEXT`は`root`でなければ拒否する | 誰が`root`であるかと、プログラムを探す経路を変える変数である |
| 間違ったパスワード | 約2秒待つ | 同じ | |
| 管理者権限でツールを実行するとき | | `ls`、`sh`のようなツールとシェルは、ツールフォルダーのファイルではなく`zacosh.exe`自身で実行する | ツールフォルダーはユーザーが変更できる |
| 権限が変わったことを知るタイミング | すぐ | 他のプログラムが権限を変更したことは最大0.3秒後に知る (同じシェルとツールが変更したものはすぐ) | ファイルを毎回開き直さないように、少しの間記憶する |

### systemctl、service、journalctl

systemd の仕事のうち、サービスユニットを起動し、停止し、調べる部分だけがある。常に動いているマネージャ(PID 1)はなく、サービスごとにウィンドウのない監督プロセスが 1 つ動く。

| 項目 | Red Hat | zacosh | 理由 |
|---|---|---|---|
| ユニットの種類 | サービス、ソケット、タイマー、ターゲット、マウントなど | `.service`、`.timer`、`.target`。ほかの種類を起動しようとすると、そう知らせる。ほかのユニットが `Wants=`・`Requires=` で指したもの(ソケット、マウント、デバイス)は、すでにあるものとして飛ばす | サービスの代わりにソケットを開くことやディスクをつなぐことは Windows がする |
| ユニットファイルの場所 | `/etc/systemd/system`、`/run/systemd/system`、`/usr/lib/systemd/system` | 同じ(`/usr/local/lib/systemd/system` も)。追加ファイル(`名前.service.d/*.conf`)も読む。種類全体への追加(`service.d`)と名前の前半への追加(`foo-.service.d`)は読まない | |
| 読む項目 | 数百 | `Description`、`Type`(`simple`・`forking`・`oneshot`。`notify` などは `simple` として扱う)、`ExecStartPre`・`ExecStart`・`ExecStartPost`・`ExecReload`・`ExecStop`・`ExecStopPost`、`Restart`、`RestartSec`、`TimeoutStopSec`、`RemainAfterExit`、`PIDFile`、`User`、`WorkingDirectory`、`Environment`、`EnvironmentFile`、`KillSignal`、`WantedBy`、`Alias`、`Requires`・`BindsTo`・`Wants`・`After`・`PartOf`、タイマーの `OnCalendar`・`OnBootSec`・`OnStartupSec`・`OnActiveSec`・`OnUnitActiveSec`・`OnUnitInactiveSec`・`Persistent`・`Unit`。ほかは無視する | サンドボックス、cgroup の上限、権限の削減は Windows に対応するものがない |
| 順序と依存(`After=`、`Requires=`、`Wants=`) | すべてのユニットのグラフを一度に解く | 起動するとき、そのユニットが頼るものを先に起動する。`Requires=`・`BindsTo=` と `After=` にあるものは起動し終わるまで待ち、ほかの `Wants=` は起動するだけである。`Requires=` したものがないか起動できなければ `dependency` で失敗する。停止や再起動をすると、そこに `Requires=`・`BindsTo=`・`PartOf=` で結ばれたものも同じようにする。`Before=`、`Conflicts=`、`Requisite=`、`Condition…=` はなく、`network.target`・`multi-user.target` のような標準のターゲットはすでに達したものとする(管理者が `/etc` でそこに有効にしたものだけを起動する)。`BindsTo=` したユニットが自分で死んでも、つられて止まりはしない | 常に動いているマネージャがなく、ユニットごとの監督が自分の分をする。Windows が起動してログインしたなら、ブートの段階はすべて過ぎている |
| サービスのプロセスのまとまり | cgroup | 名前付きの Job Object。`stop` は `KillSignal` を主プロセスに送り、`TimeoutStopSec`(最大 90 秒)の後でまとまりごと終わらせる | cgroup がない |
| 再起動 | `Restart=`、`StartLimitBurst=` など | `Restart=` に従う。10 秒以内に 5 回起動するとやめる(`start-limit-hit`)。上限は変えられない | |
| コマンドの実行方法 | systemd が自分で `execve` する | 監督がシェルに任せる。Linux プログラム、スクリプト、Windows プログラムが使える。`$変数` と `${変数}` は systemd の規則で展開する | シェルがプログラムの種類を見分けて起動する |
| タイマー(`.timer`) | マネージャが時刻を守る | タイマーごとの監督プロセスが時刻を守る。カレンダー表現は、曜日、範囲(`Mon..Fri`)、並び、刻み(`0/15`)、`daily`・`weekly` のような略語、末尾の `UTC` がわかる。月の終わりから数える日(`~`)と `UTC` 以外のタイムゾーン名はわからず、そういう行は無視する。回は 1 秒単位で合い、`AccuracySec=`、`RandomizedDelaySec=`、`WakeSystem=` はない。`OnBootSec=` は Windows を起動した時から数える。コンピュータが眠っていた間の回は、`Persistent=true` のときだけ、目覚めてから一度行う | |
| 有効にしたサービスが起動する時 | ブート時 | そのユーザーが Windows にログインした時(`HKCU\…\Run` の「ZacoShell services」)。そのとき起動するのは `multi-user.target`(と `default.target`、`graphical.target`)に有効にしたサービスと、`timers.target` に有効にしたタイマーだけで、パッケージがほかのターゲットに有効にしたもの(`getty@tty1` など)は起動しない。有効なものがなければその値を消す。既定のルートフォルダでだけ登録する | ログイン前にはこのシェルのものは動かない |
| 記録(`journalctl`) | ジャーナル(バイナリ)、すべてのユニットとカーネル | サービスが標準出力とエラーに書いたものを `/var/log/journal/ユニット.log` にそのまま集める。行ごとの時刻は付かず(マネージャの行にだけ付く)、意味があるのは `-u`、`-n`、`-f`、`-r` だけである。`--since` などは受け取るだけ。Red Hat と同じく、見られるのは `root` と `wheel` のメンバーだけ | ジャーナルがない |
| `status` のプロセス一覧 | cgroup のプロセス | まとまりのプロセスから監督を除いたもの。`Memory:` と `CPU:` の行はない | |
| 権限 | polkit | 起動・停止・有効化・無効化・`kill`・`reset-failed`・`daemon-reload` は `root` だけ。ほかは誰でも | polkit がない |
| `daemon-reload` | ユニットファイルを読み直す | することがない(使うたびに読む)。動いているサービスは次の起動で新しいファイルを見る | |
| `service` | `/etc/init.d` のスクリプトも動かす | `systemctl` に渡すだけ | init スクリプトがない |
| `--user`、`mask`、`edit`、`isolate`、`list-dependencies`、`set-default` など | ある | ない | |
| パッケージに入っている `systemctl` | | `systemd` パッケージを入れても、シェルに入っているものを使う | そのプログラムは PID 1 の systemd と話す必要がある |
