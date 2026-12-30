//! 도구 컨텍스트. `ls`, `cat`, `grep` 같은 유닉스 도구를 라이브러리 함수로 구현한다.
//!
//! 도구는 실행 파일이 아니다. 쉘은 도구를 자기 프로세스 안에서 함수로 부르고,
//! 도구 이름으로 불린 실행 파일(`ls.exe`)도 같은 함수를 부른다.

pub mod application;
pub mod domain;
pub mod infrastructure;
pub mod interface;
