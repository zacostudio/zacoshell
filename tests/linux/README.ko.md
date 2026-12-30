# Linux 시험 프로그램

[English](README.md) | **한국어** | [日本語](README.ja.md)

`guest.elf`는 `guest/`의 소스를 정적으로 링크한 x86-64 Linux 실행 파일이다(Rust 표준 라이브러리와 musl).
zacosh가 Linux 프로그램을 실행하는지 시험하는 데 쓴다.

다시 만들려면:

```
rustup target add x86_64-unknown-linux-musl
cd tests/linux/guest
cargo build --release
cp target/x86_64-unknown-linux-musl/release/guest ../guest.elf
```

링크는 Rust에 든 `rust-lld`가 한다. 다른 도구는 필요 없다.
