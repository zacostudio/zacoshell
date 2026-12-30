//! Linux 프로그램 실행 컨텍스트.
//!
//! x86-64 Linux 실행 파일(ELF)을 Windows 프로세스 안에서 그대로 실행한다. 기계어는 번역하지 않고,
//! 운영체제와의 경계(시스템 콜, 메모리 배치, 파일 시스템)만 옮긴다. 설계는 `docs/linux-runtime.md`에 있다.

pub mod application;
pub mod domain;
pub mod infrastructure;
