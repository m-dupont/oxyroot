#![no_main]

use libfuzzer_sys::fuzz_target;

/// Upper bound on the output buffer allocated per fuzz input so a crafted
/// header cannot trigger an OOM kill.
const MAX_DST_LEN: usize = 1024 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    let requested = usize::from(u16::from_le_bytes([data[0], data[1]]));
    let dst_len = requested.min(MAX_DST_LEN);
    let mut dst = vec![0u8; dst_len];
    let _ = oxyroot::rcompress::decompress(&mut dst, &data[2..]);
});
