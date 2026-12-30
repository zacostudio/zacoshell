//! 운영체제의 난수.

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

/// `buffer`를 암호에 쓸 수 있는 난수로 채운다. 실패하면 `false`다.
pub fn fill(buffer: &mut [u8]) -> bool {
    for chunk in buffer.chunks_mut(1 << 20) {
        // SAFETY: `chunk`는 그 길이만큼 쓸 수 있는 버퍼다. 알고리즘 핸들 없이 시스템 기본 난수를 쓴다.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status != 0 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_fills_differ() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        assert!(super::fill(&mut a) && super::fill(&mut b));
        assert_ne!(a, b);
    }
}
