//! 실행 컨텍스트(핵심 도메인). 쉘 상태, 단어 확장, 리디렉션, 명령 실행, 내장 명령을 담당한다.

pub mod application;
pub mod domain;
pub mod infrastructure;
pub mod interface;
