//! JBash literal-word classifier. False negatives simply use full shell expansion.

const fn plain(b: u8) -> bool {
    matches!(b, b'+'..=b':' | b'=' | b'@'..=b'Z' | b'_' | b'a'..=b'z')
}

const TABLE: [bool; 256] = {
    let mut table = [false; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = plain(i as u8);
        i += 1;
    }
    table
};

#[inline]
pub fn scalar(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(|&b| TABLE[usize::from(b)])
}

#[inline]
pub fn literal(bytes: &[u8]) -> bool {
    #[cfg(not(feature = "rust-scan"))]
    if bytes.len() >= 32 {
        #[cfg(target_arch = "aarch64")]
        return neon(bytes);
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("ssse3") {
            // SAFETY: checked the instruction set above.
            return unsafe { ssse3(bytes) };
        }
    }
    scalar(bytes)
}

// The low nibble selects a bitset of permitted high nibbles. Non-ASCII
// bytes select zero in the high table and always take the full expander.
#[cfg(all(
    not(feature = "rust-scan"),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
const MASKS: [[u8; 16]; 2] = {
    let mut masks = [[0; 16]; 2];
    let mut i = 0;
    while i < 128 {
        if TABLE[i] {
            masks[0][i & 15] |= 1 << (i >> 4);
        }
        masks[1][i >> 4] = 1 << (i >> 4);
        i += 1;
    }
    masks
};

#[cfg(all(target_arch = "aarch64", not(feature = "rust-scan")))]
fn neon(bytes: &[u8]) -> bool {
    use std::arch::aarch64::*;
    let (blocks, tail) = bytes.as_chunks::<16>();
    // SAFETY: NEON is baseline on Apple Silicon. All loads use full arrays.
    let ok = unsafe {
        let lo = vld1q_u8(MASKS[0].as_ptr());
        let hi = vld1q_u8(MASKS[1].as_ptr());
        let mut valid = vdupq_n_u8(255);
        for block in blocks {
            let input = vld1q_u8(block.as_ptr());
            let mask = vqtbl1q_u8(lo, vandq_u8(input, vdupq_n_u8(15)));
            let bit = vqtbl1q_u8(hi, vshrq_n_u8::<4>(input));
            valid = vandq_u8(valid, vtstq_u8(mask, bit));
        }
        vminvq_u8(valid) != 0
    };
    ok && (tail.is_empty() || scalar(tail))
}

#[cfg(all(target_arch = "x86_64", not(feature = "rust-scan")))]
#[target_feature(enable = "ssse3")]
unsafe fn ssse3(bytes: &[u8]) -> bool {
    use std::arch::x86_64::*;
    let (blocks, tail) = bytes.as_chunks::<16>();
    // SAFETY: unaligned loads read exactly one complete array each.
    let ok = unsafe {
        let lo = _mm_loadu_si128(MASKS[0].as_ptr().cast());
        let hi = _mm_loadu_si128(MASKS[1].as_ptr().cast());
        let mut bad = _mm_setzero_si128();
        for block in blocks {
            let input = _mm_loadu_si128(block.as_ptr().cast());
            let mask = _mm_shuffle_epi8(lo, input);
            let bit = _mm_shuffle_epi8(
                hi,
                _mm_and_si128(_mm_srli_epi16::<4>(input), _mm_set1_epi8(15)),
            );
            bad = _mm_or_si128(
                bad,
                _mm_cmpeq_epi8(_mm_and_si128(mask, bit), _mm_setzero_si128()),
            );
        }
        _mm_movemask_epi8(bad) == 0
    };
    ok && (tail.is_empty() || scalar(tail))
}
