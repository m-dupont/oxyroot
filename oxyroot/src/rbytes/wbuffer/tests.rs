use crate::Marshaler;
use crate::rbytes::consts::{K_MAX_MAP_COUNT, kByteCountMask};
use crate::rbytes::wbuffer::{RefKey, WBuffer, encode_byte_count};
use crate::rbytes::{Error, RVersioner, Result};
use crate::root::traits::{Named, Object};

struct EmptyObj;

impl Object for EmptyObj {
    fn class(&self) -> &'_ str {
        "TEmptyObj"
    }
}

impl Named for EmptyObj {
    fn name(&self) -> &'_ str {
        "empty"
    }
    fn title(&self) -> &'_ str {
        ""
    }
}

impl RVersioner for EmptyObj {
    fn rversion(&self) -> i16 {
        1
    }
}

impl Marshaler for EmptyObj {
    fn marshal(&self, _w: &mut WBuffer) -> Result<i64> {
        Ok(0)
    }
}

#[test]
fn write_object_any_on_empty_buffer_does_not_underflow() {
    // the trace-logging slice start used to be computed as `self.w.p.len() - 1`,
    // which underflows (and panics in debug builds) on an empty buffer.
    let mut w = WBuffer::new(0);
    let obj = EmptyObj;
    let _n = w.write_object_any(&obj, RefKey::Ptr(0x1234));
}

#[test]
fn write_class_on_empty_buffer_does_not_underflow() {
    let mut w = WBuffer::new(0);
    let obj = EmptyObj;
    let _bcnt = w.write_class(0, &obj, RefKey::Ptr(0x5678));
}

/// `RefKey::Ptr(v)` and `RefKey::Id(v)` with the same numeric value `v`
/// must be stored and resolved as two distinct reference offsets: the
/// raw-pointer key space and the synthetic-atomic-ID key space can never
/// collide silently.
#[test]
fn refkey_ptr_and_id_with_same_value_do_not_collide() -> Result<()> {
    let mut w = WBuffer::new(0);
    let obj = EmptyObj;
    const V: usize = 0xabcd;

    // register a pointer reference (beg = object start, before any header)
    let _bcnt = w.write_class(1, &obj, RefKey::Ptr(V));
    // register an ID reference with the exact same numeric value, but a
    // different object start offset (beg = 2)
    let _bcnt2 = w.write_class(2, &obj, RefKey::Id(V));

    // both keys coexist in refs_p as distinct entries
    assert_eq!(w.refs_p.len(), 2);
    let off_ptr = w.refs_p[&RefKey::Ptr(V)];
    let off_id = w.refs_p[&RefKey::Id(V)];

    // they resolve to different offsets: the equal numeric value V in the
    // two key domains did not collide (one entry would have been
    // overwritten, leaving refs_p.len() == 1)
    assert_ne!(off_ptr, off_id);
    assert_eq!(off_ptr, 1 + crate::rbytes::consts::kMapOffset);
    assert_eq!(off_id, 2 + crate::rbytes::consts::kMapOffset);

    Ok(())
}

/// Valid byte counts (0 and typical record sizes) encode to
/// `(cnt as u32) | kByteCountMask`, setting the mask bit without
/// corrupting the lower 30 bits.
#[test]
fn encode_byte_count_valid_counts_set_mask_bit_only() {
    for cnt in [0usize, 1, 4, 0xFF, 1024, 0x1234_5678] {
        assert!(cnt < K_MAX_MAP_COUNT);
        let encoded = encode_byte_count(cnt).expect("valid count must encode");
        assert_eq!(
            encoded,
            (cnt as u32) | kByteCountMask as u32,
            "encoding of {cnt}"
        );
        // the mask bit is set and the lower 30 bits carry the exact count
        assert_eq!(encoded & kByteCountMask as u32, kByteCountMask as u32);
        assert_eq!(encoded & !kByteCountMask as u32, cnt as u32);
    }
}

/// The exact maximum allowed count (`K_MAX_MAP_COUNT - 1`) encodes;
/// ROOT rejects `cnt >= kMaxMapCount` (TBufferFile.cxx:352), so
/// `K_MAX_MAP_COUNT` itself — the first disallowed value — must error.
#[test]
fn encode_byte_count_boundary_matches_root_ge_comparison() {
    // last allowed value: encodes without touching the mask bit
    let max_ok = encode_byte_count(K_MAX_MAP_COUNT - 1).expect("K_MAX_MAP_COUNT - 1 is allowed");
    assert_eq!(
        max_ok,
        ((K_MAX_MAP_COUNT - 1) as u32) | kByteCountMask as u32
    );
    // first disallowed value: rejected (ROOT's bound is `>=`, not `>`)
    assert!(matches!(
        encode_byte_count(K_MAX_MAP_COUNT),
        Err(Error::Format(_))
    ));
    assert!(matches!(
        encode_byte_count(K_MAX_MAP_COUNT + 1),
        Err(Error::Format(_))
    ));
}

/// Counts beyond the 32-bit word are rejected before any truncation can
/// happen, without allocating anything near their size.
#[test]
fn encode_byte_count_rejects_huge_counts_without_truncation() {
    assert!(matches!(
        encode_byte_count(u32::MAX as usize),
        Err(Error::Format(_))
    ));
    assert!(matches!(
        encode_byte_count(usize::MAX),
        Err(Error::Format(_))
    ));
}

/// `set_header` rejects a negative byte count (a `hdr.pos` ahead of the
/// write position) instead of wrapping it into a corrupt `kByteCountMask`
/// header.
#[test]
fn set_header_rejects_negative_byte_count() {
    let mut w = WBuffer::with_size(0, 64);
    // write a placeholder header at pos 0, then move *backwards* so that
    // `cur - hdr.pos - 4` is negative.
    let mut hdr = w.write_header("TFoo", 1).unwrap();
    // shrink the current position by hand to simulate an out-of-order
    // set_header (negative count): pos() is derived from `Wbuff.c`.
    w.w.c = 0;
    hdr.pos = 16; // pretend the header lives at offset 16
    let r = w.set_header(hdr);
    assert!(matches!(r, Err(Error::Format(_))), "got {r:?}");
}

/// `write_stl_string_member` must emit the ROOT 6.40.06 in-struct
/// `std::string` framing, verified byte-for-byte against a ROOT-written
/// basket (compression 0, `frame.root`, decoded in the investigation):
///
/// * `"hi"` (len 2) -> `40 00 00 05 00 0A 02 68 69` (masked count 5 =
///   the whole `00 0A 02 68 69` block, one length byte, no NUL),
/// * `""` (empty) -> `40 00 00 03 00 0A 00` (count 3),
/// * a 300-byte string (len > 254) -> count `40 00 01 33` (307 = 2 + 5 +
///   300), `00 0A FF 00 00 01 2C` then the raw bytes.
#[test]
fn write_stl_string_member_matches_root_6_40_06_framing() {
    let long_expected: Vec<u8> = [
        &[
            0x40, 0x00, 0x01, 0x33, 0x00, 0x0A, 0xFF, 0x00, 0x00, 0x01, 0x2C,
        ][..],
        &[b'x'; 300][..],
    ]
    .concat();
    let long_s = "x".repeat(300);

    let cases: [(&str, &[u8]); 3] = [
        (
            "hi",
            &[0x40, 0x00, 0x00, 0x05, 0x00, 0x0A, 0x02, b'h', b'i'],
        ),
        ("", &[0x40, 0x00, 0x00, 0x03, 0x00, 0x0A, 0x00]),
        (&long_s, &long_expected),
    ];

    for (s, expected) in cases {
        let mut w = WBuffer::new(0);
        w.write_stl_string_member(s).expect("write");
        let bytes = w.buffer();
        assert_eq!(
            bytes.as_slice(),
            expected,
            "framing of {:?}",
            &s[..s.len().min(8)]
        );
    }
}

/// The masked u32 count written by `write_stl_string_member` must cover
/// exactly the string block that follows (marker + length prefix + raw
/// bytes) — including the `00 0A` marker — for every length class
/// (empty, short, exactly-255 boundary, long, multi-byte UTF-8).
#[test]
fn write_stl_string_member_count_covers_whole_block() {
    let cases: [&str; 5] = ["", "h", &"a".repeat(254), &"a".repeat(255), "héllo 🚀"];

    for s in cases {
        let mut w = WBuffer::new(0);
        w.write_stl_string_member(s).expect("write");
        let bytes = w.buffer();

        let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        // mask bit set, lower 30 bits = block length
        assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
        let cnt = (count & !kByteCountMask as u32) as usize;
        assert_eq!(
            cnt,
            bytes.len() - 4,
            "count must cover the whole block for {:?}",
            &s[..s.len().min(8)]
        );
        // the block starts with the 00 0A marker
        assert_eq!(&bytes[4..6], &[0x00, 0x0A]);
    }
}

/// The `write_stl_vec_*` helpers must emit the ROOT 6.40.06 in-struct
/// `std::vector<T>` framing byte-for-byte, verified against the ROOT-written
/// `ProbeAll` probe file (compression 0, unsplit branch):
///
/// * an empty `vector<int>` -> `40 00 00 06 00 0A 00 00 00 00` (10 bytes:
///   masked count 6 = version (2) + n (4), version `00 0A`, n = 0),
/// * a 3-element `vector<int>` `[1, -2, 3]` -> masked count 0x12 (18 = 2 +
///   4 + 12), `00 0A`, n = 3, then 12 raw BE bytes,
/// * a 2-element `vector<bool>` `[true, true]` -> masked count 0x08 (8 = 2
///   + 4 + 2), `00 0A`, n = 2, body `01 01` (ONE byte per element, NOT
///     bit-packed),
/// * `vector<string>` `["hi", ""]` -> masked count 0x0A (10 = 2 + 4 + 3 +
///   1), `00 0A`, n = 2, then the bare `WriteStdString` blocks `02 68 69`
///   and `00` (NO per-element `00 0A`).
#[test]
fn write_stl_vec_helpers_match_root_6_40_06_framing() {
    // empty vector<int>: 10-byte header only.
    let mut w = WBuffer::new(0);
    w.write_stl_vec_i32(&[]).expect("write");
    assert_eq!(
        w.buffer().as_slice(),
        &[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]
    );

    // vector<int> [1, -2, 3]: count 18, n = 3, 12 raw BE bytes.
    let mut w = WBuffer::new(0);
    w.write_stl_vec_i32(&[1, -2, 3]).expect("write");
    let mut expected: Vec<u8> = vec![0x40, 0x00, 0x00, 0x12, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x03];
    expected.extend_from_slice(&1i32.to_be_bytes());
    expected.extend_from_slice(&(-2i32).to_be_bytes());
    expected.extend_from_slice(&3i32.to_be_bytes());
    assert_eq!(w.buffer().as_slice(), expected.as_slice());

    // vector<bool> [true, true]: one byte per element (01 01), count 8.
    let mut w = WBuffer::new(0);
    w.write_stl_vec_bool(&[true, true]).expect("write");
    assert_eq!(
        w.buffer().as_slice(),
        &[
            0x40, 0x00, 0x00, 0x08, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02, 0x01, 0x01
        ]
    );

    // vector<string> ["hi", ""]: bare WriteStdString blocks, no per-
    // element 00 0A.
    let mut w = WBuffer::new(0);
    w.write_stl_vec_string(&["hi".to_string(), String::new()])
        .expect("write");
    let expected: Vec<u8> = [
        &[0x40, 0x00, 0x00, 0x0A, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02][..],
        &[0x02, b'h', b'i'][..],
        &[0x00][..],
    ]
    .concat();
    assert_eq!(w.buffer().as_slice(), expected.as_slice());

    // A 300-byte string element uses the 0xFF + BE u32 length escape.
    let mut w = WBuffer::new(0);
    w.write_stl_vec_string(&["x".repeat(300)]).expect("write");
    let bytes = w.buffer();
    let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    // 2 + 4 + (5 + 300) = 311
    assert_eq!(count & !kByteCountMask as u32, 311);
    assert_eq!(&bytes[4..6], &[0x00, 0x0A]);
    assert_eq!(&bytes[8..10], &0x0001u16.to_be_bytes()); // n = 1
    assert_eq!(bytes[10], 0xFF);
    assert_eq!(&bytes[11..15], &300u32.to_be_bytes());
}

/// A `write_stl_vec_*` helper: writes one vector member into `w`.
type WriteStlVecFn = fn(&mut WBuffer) -> Result<()>;

/// The masked u32 count written by every `write_stl_vec_*` helper must
/// cover exactly `version (2) + n (4) + body` for every element width
/// and length class (empty, single, multi).
#[test]
fn write_stl_vec_count_covers_whole_block() {
    // (write closure, body length per element) pairs.
    let cases: Vec<(WriteStlVecFn, usize)> = vec![
        (|w| w.write_stl_vec_i8(&[]), 1),
        (|w| w.write_stl_vec_i8(&[1, 2, 3]), 1),
        (|w| w.write_stl_vec_u8(&[0, 255]), 1),
        (|w| w.write_stl_vec_i16(&[1, -2]), 2),
        (|w| w.write_stl_vec_u16(&[0, 65535]), 2),
        (|w| w.write_stl_vec_i32(&[1, -2, 3]), 4),
        (|w| w.write_stl_vec_u32(&[0, u32::MAX]), 4),
        (|w| w.write_stl_vec_i64(&[1, -2, 3]), 8),
        (|w| w.write_stl_vec_u64(&[0, u64::MAX]), 8),
        (|w| w.write_stl_vec_f32(&[1.5, -2.5]), 4),
        (|w| w.write_stl_vec_f64(&[1.5, -2.5, 3.5]), 8),
        (|w| w.write_stl_vec_bool(&[true, false]), 1),
        (
            |w| w.write_stl_vec_string(&["hi".to_string(), String::new()]),
            0,
        ),
    ];

    for (write, width) in cases {
        let mut w = WBuffer::new(0);
        write(&mut w).expect("write");
        let bytes = w.buffer();

        let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
        let cnt = (count & !kByteCountMask as u32) as usize;
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        assert_eq!(version, 0x000A, "version must be 0x000A");
        // The body length is either n * width (fixed width) or the sum
        // of the string blocks (variable width): for the string case the
        // count check below uses the full consumed length instead.
        if width > 0 {
            let n = i32::from_be_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
            assert_eq!(cnt, 2 + 4 + n * width, "count mismatch");
            assert_eq!(bytes.len(), 10 + n * width, "layout mismatch");
        } else {
            assert_eq!(cnt, bytes.len() - 4, "count must cover the block");
        }
    }
}

/// A two-primitive test struct for the nested framing tests: the bare
/// member sequence of `marshal` is `code i32` + `pt f32` (8 bytes).
#[derive(Debug, PartialEq)]
struct SimpleNested {
    code: i32,
    pt: f32,
}

impl Marshaler for SimpleNested {
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        let beg = w.pos();
        w.write_i32(self.code)?;
        w.write_f32(self.pt)?;
        Ok(w.pos() - beg)
    }
}

/// `write_struct_nested_array_member` must emit N CONSECUTIVE per-element
/// `WriteClassBuffer` frames (`[masked u32 count][i16 version = 1][member
/// sequence]`) with NO outer array frame and no extra wrapper — the
/// layout decoded from the ROOT-written probe file for a
/// `fixed[Inner; 2]` member.
#[test]
fn write_struct_nested_array_member_matches_probe_framing() {
    let elems = [
        SimpleNested { code: 7, pt: 1.5 },
        SimpleNested { code: -1, pt: 0.0 },
    ];
    let mut w = WBuffer::new(0);
    w.write_struct_nested_array_member(&elems).expect("write");
    let bytes = w.buffer();

    // Each element frame: count = version (2) + 4 + 4 = 10, version 1,
    // then the 8 bare member bytes.
    let mut expected: Vec<u8> = Vec::new();
    for e in &elems {
        expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0A]);
        expected.extend_from_slice(&[0x00, 0x01]);
        expected.extend_from_slice(&e.code.to_be_bytes());
        expected.extend_from_slice(&e.pt.to_be_bytes());
    }
    assert_eq!(bytes.len(), 2 * 14, "no outer array frame: 2 * 14 bytes");
    assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
}

/// `write_struct_vec_nested_member` must emit the object-wise
/// `[masked u32 count][u16 version = 0x000A][i32 n][per-element
/// WriteClassBuffer frames]` framing with the count covering
/// `version (2) + n (4) + all element frames`, and the full 10-byte
/// header for an empty vector.
#[test]
fn write_struct_vec_nested_member_matches_probe_framing() {
    // Empty vector: the full 10-byte header, nothing else.
    let mut w = WBuffer::new(0);
    w.write_struct_vec_nested_member(&Vec::<SimpleNested>::new())
        .expect("write");
    assert_eq!(
        w.buffer().as_slice(),
        &[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]
    );

    // Two elements: each frame is 14 bytes, count = 2 + 4 + 28 = 34.
    let elems = [
        SimpleNested { code: 7, pt: 1.5 },
        SimpleNested { code: -1, pt: 0.0 },
    ];
    let mut w = WBuffer::new(0);
    w.write_struct_vec_nested_member(&elems).expect("write");
    let bytes = w.buffer();

    let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
    assert_eq!((count & !kByteCountMask as u32) as usize, 34);
    assert_eq!(&bytes[4..6], &[0x00, 0x0A], "object-wise version");
    assert_eq!(&bytes[6..10], &2i32.to_be_bytes(), "n = 2");

    let mut expected: Vec<u8> = vec![0x40, 0x00, 0x00, 0x22, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02];
    for e in &elems {
        expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0A]);
        expected.extend_from_slice(&[0x00, 0x01]);
        expected.extend_from_slice(&e.code.to_be_bytes());
        expected.extend_from_slice(&e.pt.to_be_bytes());
    }
    assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
}

// ------------------------------------------------------------------
// Lot 7c-2: split `Vec<Inner>` writing (`kSTLNode` / `kSTLMemberNode`)
// ------------------------------------------------------------------

/// The `kSTLNode` element-count column is ONE bare 4-byte big-endian
/// `i32` with no `00 0A` version field and no byte-count header (ROOT
/// 6.40.06 probe: `n = 0, 1, 3` -> `00 00 00 00`, `00 00 00 01`,
/// `00 00 00 03`), and `write_stl_vec_len` reports the count it wrote so
/// the split writer can sync `fMaximum` from the same value.
#[test]
fn write_stl_vec_len_is_a_bare_big_endian_i32() {
    for (n, expected) in [
        (0usize, vec![0x00, 0x00, 0x00, 0x00]),
        (1, vec![0x00, 0x00, 0x00, 0x01]),
        (3, vec![0x00, 0x00, 0x00, 0x03]),
        (300, vec![0x00, 0x00, 0x01, 0x2c]),
    ] {
        let mut w = WBuffer::new(0);
        let (count, written) = w.write_stl_vec_len(n).expect("write");
        assert_eq!(count, n, "returned element count");
        assert_eq!(written, 4, "the count column is exactly 4 bytes");
        assert_eq!(
            w.p(),
            &expected,
            "n = {n}: got {:x?}, expected {expected:x?}",
            w.p()
        );
    }
}

/// An element count that does not fit an `i32` is an error, never a
/// silent truncation (ROOT stores the container size as an `Int_t`).
#[test]
fn write_stl_vec_len_rejects_an_oversized_count() {
    let mut w = WBuffer::new(0);
    let err = w.write_stl_vec_len(i32::MAX as usize + 1).unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    assert!(w.p().is_empty(), "nothing is written on error");
}

/// The `String` column of a split `Vec<Inner>` writes ONE
/// `[masked u32 count][00 0A]` header for the whole column followed by
/// `n` bare `TString`s — and ALWAYS writes the header, even when the
/// vector is empty (ROOT 6.40.06 probe: `n = 0` -> 6 bytes).
#[test]
fn write_stl_member_strings_is_byte_exact_against_the_root_probe() {
    // n = 0: the header alone, `40 00 00 02 00 0a` (6 bytes).
    let mut w = WBuffer::new(0);
    let n = w
        .write_stl_member_strings(std::iter::empty())
        .expect("write");
    assert_eq!(n, 6);
    assert_eq!(
        w.p(),
        &vec![0x40, 0x00, 0x00, 0x02, 0x00, 0x0a],
        "empty column: got {:x?}",
        w.p()
    );

    // n = 1 with the empty string: `40 00 00 03 00 0a 00` (7 bytes).
    let mut w = WBuffer::new(0);
    let n = w.write_stl_member_strings([""]).expect("write");
    assert_eq!(n, 7);
    assert_eq!(
        w.p(),
        &vec![0x40, 0x00, 0x00, 0x03, 0x00, 0x0a, 0x00],
        "one empty string: got {:x?}",
        w.p()
    );

    // n = 1 with a UTF-8 string (`héllo`, 6 bytes): the length is the
    // BYTE length, the raw UTF-8 bytes follow verbatim (13 bytes).
    let mut w = WBuffer::new(0);
    let n = w.write_stl_member_strings(["héllo"]).expect("write");
    assert_eq!(n, 13);
    assert_eq!(
        w.p(),
        &vec![
            0x40, 0x00, 0x00, 0x09, 0x00, 0x0a, 0x06, 0x68, 0xc3, 0xa9, 0x6c, 0x6c, 0x6f
        ],
        "one UTF-8 string: got {:x?}",
        w.p()
    );

    // n = 2: `40 00 00 07 00 0a 01 78 02 79 7a` (11 bytes) — the marker
    // appears ONCE for the column, never per element.
    let mut w = WBuffer::new(0);
    let n = w.write_stl_member_strings(["x", "yz"]).expect("write");
    assert_eq!(n, 11);
    assert_eq!(
        w.p(),
        &vec![
            0x40, 0x00, 0x00, 0x07, 0x00, 0x0a, 0x01, 0x78, 0x02, 0x79, 0x7a
        ],
        "two strings: got {:x?}",
        w.p()
    );
}

/// A `String` column element longer than 254 bytes switches to the
/// `0xFF` + `u32` length encoding, and the masked u32 count covers the
/// whole column (ROOT 6.40.06 probe with `["", "A" * 300, "Ω"]`: 315
/// bytes, count `0x137` = 311 = 2 + 1 + (5 + 300) + 3).
#[test]
fn write_stl_member_strings_handles_a_long_utf8_element() {
    let long = "A".repeat(300);
    let mut w = WBuffer::new(0);
    let n = w
        .write_stl_member_strings(["", long.as_str(), "Ω"])
        .expect("write");

    let bytes = w.buffer();
    assert_eq!(bytes.len(), n as usize);
    // The masked u32 count covers `00 0A` + every bare TString block.
    let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
    let payload = (count & !kByteCountMask as u32) as usize;
    assert_eq!(payload, bytes.len() - 4, "count covers the payload");
    // `00 0A` marker + `""` (1 byte) + `"A"*300` (5 + 300) + `"Ω"` (3).
    assert_eq!(payload, 2 + 1 + (5 + 300) + 3);

    let mut expected: Vec<u8> = vec![0x40, 0x00, 0x01, 0x37, 0x00, 0x0a];
    // "" -> a single zero length byte.
    expected.push(0x00);
    // "A" * 300 -> 0xFF escape + u32 BE byte count + the raw bytes.
    expected.push(0xFF);
    expected.extend_from_slice(&300u32.to_be_bytes());
    expected.extend_from_slice(long.as_bytes());
    // "Ω" -> U+03A9 = 0xce 0xa9, 2 UTF-8 bytes.
    expected.push(0x02);
    expected.extend_from_slice(&[0xce, 0xa9]);

    assert_eq!(bytes.len(), 315, "total column length");
    assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
}

/// The count column and the string column are independent: writing a
/// count followed by a string column produces the exact concatenation
/// ROOT's basket holds for a split `Vec<Inner>` entry.
#[test]
fn write_stl_vec_len_and_member_strings_concatenate() {
    let mut w = WBuffer::new(0);
    let (_, count_bytes) = w.write_stl_vec_len(2).expect("count");
    let str_bytes = w.write_stl_member_strings(["a", "b"]).expect("strings");

    let mut expected: Vec<u8> = vec![0x00, 0x00, 0x00, 0x02];
    // Marker `00 0A` + two 2-byte TString blocks = 6 payload bytes.
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x06, 0x00, 0x0a, 0x01, 0x61, 0x01, 0x62]);
    let bytes = w.buffer();
    assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
    assert_eq!(count_bytes + str_bytes, bytes.len() as i64);
}
