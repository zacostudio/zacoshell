//! 쉘이 넘겨준 3번부터의 파일 (`exec 9>잠금; flock -n 9`)을 적은 글. 적는 쪽인 쉘과 같은 코드로 읽는다.

pub use zacosh_kernel::domain::descriptor::{Lent, VARIABLE, parse};
