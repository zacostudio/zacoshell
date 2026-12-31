//! 기억해 둔 것이 낡았는지 볼 때 쓰는 거친 시계.
//!
//! 정확한 시계는 읽을 때마다 10마이크로초 가까이 드는 컴퓨터(가상 컴퓨터)가 있다. 파일마다 여러 번 읽으면 파일을 보는 일
//! 자체와 맞먹는다. 여기서는 몇십 밀리초쯤 틀려도 되므로 바깥이 알려 준 싼 시계를 쓴다.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

static SOURCE: OnceLock<fn() -> Duration> = OnceLock::new();

/// 싼 시계를 알려 둔다. 프로그램이 뜰 때 한 번 부른다. 뒤로 가지 않는 시계여야 한다.
pub fn install(source: fn() -> Duration) {
    let _ = SOURCE.set(source);
}

/// 알려 둔 싼 시계의 지금. 알려 둔 것이 없으면 정확한 시계를 읽는다.
pub fn now() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    match SOURCE.get() {
        Some(source) => source(),
        None => START.get_or_init(Instant::now).elapsed(),
    }
}

/// `then`부터 흐른 시간.
pub fn since(then: Duration) -> Duration {
    now().saturating_sub(then)
}
