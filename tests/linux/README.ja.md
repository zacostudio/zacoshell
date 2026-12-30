# Linuxテストプログラム

[English](README.md) | [한국어](README.ko.md) | **日本語**

`guest.elf`は`guest/`のソースを静的にリンクしたx86-64 Linux実行ファイルである（Rust標準ライブラリとmusl）。
zacoshがLinuxプログラムを実行するかどうかをテストするのに使う。

作り直すには:

```
rustup target add x86_64-unknown-linux-musl
cd tests/linux/guest
cargo build --release
cp target/x86_64-unknown-linux-musl/release/guest ../guest.elf
```

リンクはRustに入っている`rust-lld`が行う。ほかのツールは要らない。
