//! 대화형 컨텍스트. 줄 편집, 히스토리, 자동 완성, 프롬프트를 담당한다. 실행 컨텍스트를 모른다: 읽은 줄은 조립 루트가 실행 컨텍스트에 넘긴다.

pub mod application;
pub mod domain;
pub mod infrastructure;
pub mod interface;
