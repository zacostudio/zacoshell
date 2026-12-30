//! 설치 컨텍스트. `zacosh.exe`가 자기 자신을 사용자의 폴더에 놓고(설치), 다시 지운다(제거).
//!
//! 설치 파일은 `zacosh.exe`를 `…setup.exe`라는 이름으로 복사한 것이다. 관리자 권한을 쓰지 않는다: 사용자의
//! 폴더와 사용자의 레지스트리만 건드린다.

pub mod application;
pub mod domain;
pub mod infrastructure;
