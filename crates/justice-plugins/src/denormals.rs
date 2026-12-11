//! Denormal numbers off while a plugin processes audio.
//!
//! Signals fading to silence (reverb and delay tails) pass through denormals, numbers so
//! small that x86 CPUs process them up to 100 times slower. Hosts turn on flush-to-zero and
//! denormals-are-zero around plugin processing; without it a plugin whose tail decays can
//! hog the real-time audio thread until the system kills it (Vital's reverb did).
#![allow(unsafe_code)]

/// Flush-to-zero and denormals-are-zero, restored when dropped.
pub(crate) struct NoDenormals {
    #[cfg(target_arch = "x86_64")]
    saved: u32,
}

#[cfg(target_arch = "x86_64")]
const FTZ_DAZ: u32 = 0x8040;

impl NoDenormals {
    #[allow(deprecated)] // _mm_getcsr/_mm_setcsr: deprecated in favour of inline asm, still correct
    pub(crate) fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
            // SAFETY: reading and setting the MXCSR flags only changes how this thread rounds
            // tiny floats; the old value is put back in `drop`.
            let saved = unsafe { _mm_getcsr() };
            unsafe { _mm_setcsr(saved | FTZ_DAZ) };
            Self { saved }
        }
        #[cfg(not(target_arch = "x86_64"))]
        Self {}
    }
}

impl Drop for NoDenormals {
    #[allow(deprecated)]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: as in `new`.
        unsafe {
            std::arch::x86_64::_mm_setcsr(self.saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NoDenormals;

    #[test]
    fn denormals_flush_to_zero_inside_and_not_after() {
        // Each operand through black_box, so the compiler cannot reuse one result for both.
        let quarter = || std::hint::black_box(f32::MIN_POSITIVE) / std::hint::black_box(4.0);
        {
            let _guard = NoDenormals::new();
            #[cfg(target_arch = "x86_64")]
            assert_eq!(quarter(), 0.0);
        }
        assert!(quarter() > 0.0);
    }
}
