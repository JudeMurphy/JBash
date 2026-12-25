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
    #[cfg(all(
        target_arch = "aarch64",
        target_os = "macos",
        not(feature = "rust-scan")
    ))]
    if bytes.len() >= 32 {
        return neon(bytes);
    }
    scalar(bytes)
}

#[cfg(all(
    target_arch = "aarch64",
    target_os = "macos",
    not(feature = "rust-scan")
))]
fn neon(bytes: &[u8]) -> bool {
    // Each low nibble selects a mask of allowed high nibbles.
    const MASKS: [u8; 32] = {
        let mut masks = [0; 32];
        let mut i = 0;
        while i < 128 {
            if TABLE[i] {
                masks[i & 15] |= 1 << (i >> 4);
            }
            masks[16 + (i >> 4)] = 1 << (i >> 4);
            i += 1;
        }
        masks
    };
    let (blocks, tail) = bytes.as_chunks::<32>();
    if blocks.is_empty() {
        return scalar(bytes);
    }
    let ok: u32;
    // SAFETY: caller supplies at least one block. Each iteration reads one whole
    // block. The 32-byte mask load is in bounds. All scratch registers are outputs.
    unsafe {
        std::arch::asm!(
            "ldp q0, q1, [{masks}]",
            "movi v2.16b, #15",
            "movi v3.16b, #255",
            "2:",
            "ldp q4, q5, [{src}], #32",
            "and v6.16b, v4.16b, v2.16b",
            "and v7.16b, v5.16b, v2.16b",
            "ushr v4.16b, v4.16b, #4",
            "ushr v5.16b, v5.16b, #4",
            "tbl v6.16b, {{v0.16b}}, v6.16b",
            "tbl v7.16b, {{v0.16b}}, v7.16b",
            "tbl v4.16b, {{v1.16b}}, v4.16b",
            "tbl v5.16b, {{v1.16b}}, v5.16b",
            "cmtst v4.16b, v4.16b, v6.16b",
            "cmtst v5.16b, v5.16b, v7.16b",
            "and v4.16b, v4.16b, v5.16b",
            "and v3.16b, v3.16b, v4.16b",
            "subs {n}, {n}, #1",
            "b.ne 2b",
            "uminv b3, v3.16b",
            "umov {ok:w}, v3.b[0]",
            src = inout(reg) blocks.as_ptr() => _,
            n = inout(reg) blocks.len() => _,
            masks = in(reg) MASKS.as_ptr(),
            ok = lateout(reg) ok,
            out("v0") _, out("v1") _, out("v2") _, out("v3") _,
            out("v4") _, out("v5") _, out("v6") _, out("v7") _,
            options(readonly, nostack),
        );
    }
    ok != 0 && (tail.is_empty() || scalar(tail))
}
