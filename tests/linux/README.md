# Linux test program

**English** | [한국어](README.ko.md) | [日本語](README.ja.md)

`guest.elf` is an x86-64 Linux executable statically linked from the source in `guest/` (the Rust standard library and musl).
It is used to test that zacosh runs Linux programs.

To rebuild it:

```
rustup target add x86_64-unknown-linux-musl
cd tests/linux/guest
cargo build --release
cp target/x86_64-unknown-linux-musl/release/guest ../guest.elf
```

Linking is done by `rust-lld`, which ships with Rust. No other tool is needed.
