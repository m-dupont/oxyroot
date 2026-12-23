use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::{Error, Header};
use anyhow::Result;

#[test]
fn check_header_ok() -> Result<()> {
    // 4 bytes byte-count + 4 bytes version + 4 bytes payload, pos = 12
    let buf = [0_u8; 12];
    let mut r = RBuffer::new(&buf, 0);
    let hdr = Header {
        _name: String::from("TTest"),
        vers: 1,
        pos: 0,
        len: 8,
    };
    // consume the 12 declared bytes (4-byte count field + 8 bytes payload)
    r.skip(12)?;
    r.check_header(&hdr)?;
    assert_eq!(r.pos(), 12);
    Ok(())
}

#[test]
fn check_header_mismatch() -> Result<()> {
    // only 10 bytes read while the header declares 8 bytes of payload
    let buf = [0_u8; 10];
    let mut r = RBuffer::new(&buf, 0);
    let hdr = Header {
        _name: String::from("TTest"),
        vers: 1,
        pos: 0,
        len: 8,
    };
    r.skip(10)?;
    let err = r.check_header(&hdr).unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    Ok(())
}

#[test]
fn check_header_no_byte_count() -> Result<()> {
    // hdr.len == 0 means no byte count was present: nothing is checked
    let buf = [0_u8; 3];
    let mut r = RBuffer::new(&buf, 0);
    let hdr = Header {
        _name: String::from("TTest"),
        vers: 1,
        pos: 0,
        len: 0,
    };
    r.skip(3)?;
    r.check_header(&hdr)?;
    assert_eq!(r.pos(), 3);
    Ok(())
}

#[test]
fn rbuffer_i32() -> Result<()> {
    let refs: Vec<i32> = vec![0, 32];

    for r in refs.into_iter() {
        let a = r.to_be_bytes();
        let buf = a.as_slice();
        let i = RBuffer::new(buf, 0).read_i32()?;
        assert_eq!(i, r);
    }

    Ok(())
}

#[test]
fn rbuffer_i64() -> Result<()> {
    let refs: Vec<i64> = vec![0, 32, 2i64.pow(31), -5, 2i64.pow(54)];

    for r in refs.into_iter() {
        let a = r.to_be_bytes();
        let buf = a.as_slice();
        let i = RBuffer::new(buf, 0).read_i64()?;
        assert_eq!(i, r);
    }

    Ok(())
}

#[test]
fn rbuffer_i32_seq() -> Result<()> {
    let refs: Vec<i32> = vec![0, 32, -5, 2i32.pow(30)];
    let mut refs_u8 = Vec::new();
    for r in refs.iter() {
        let bytes = r.to_be_bytes();
        for u in bytes.into_iter() {
            refs_u8.push(u)
        }
    }

    let mut buffer = RBuffer::new(refs_u8.as_slice(), 0);

    for r in refs.into_iter() {
        let i = buffer.read_i32()?;
        assert_eq!(i, r);
    }

    Ok(())
}

#[test]
fn read_string_utf8() -> Result<()> {
    // valid empty string (length byte 0)
    let mut r = RBuffer::new(&[0x00], 0);
    assert_eq!(r.read_string()?, "");

    // valid ASCII
    let mut r = RBuffer::new(&[5, b'h', b'e', b'l', b'l', b'o'], 0);
    assert_eq!(r.read_string()?, "hello");

    // valid multi-byte UTF-8: "é" is 0xc3 0xa9, "€" is 0xe2 0x82 0xac
    let mut r = RBuffer::new(&[5, 0xc3, 0xa9, 0xe2, 0x82, 0xac], 0);
    assert_eq!(r.read_string()?, "é€");

    // large string path (length byte 255 followed by a u32 length)
    let mut r = RBuffer::new(&[255, 0, 0, 0, 2, b'h', b'i'], 0);
    assert_eq!(r.read_string()?, "hi");

    // invalid UTF-8 returns Err instead of silently returning ""
    let mut r = RBuffer::new(&[2, 0xff, 0xfe], 0);
    let err = r.read_string().unwrap_err();
    assert!(
        matches!(err, Error::Utf8(_)),
        "expected Error::Utf8, got {err:?}"
    );

    // invalid UTF-8 on the large-string path too
    let mut r = RBuffer::new(&[255, 0, 0, 0, 1, 0xff], 0);
    let err = r.read_string().unwrap_err();
    assert!(
        matches!(err, Error::Utf8(_)),
        "expected Error::Utf8, got {err:?}"
    );

    Ok(())
}

#[test]
fn read_cstring_utf8() -> Result<()> {
    // valid empty string (immediate NUL)
    let mut r = RBuffer::new(&[0x00], 0);
    assert_eq!(r.read_cstring(80)?, "");

    // valid ASCII terminated by NUL within the limit
    let mut r = RBuffer::new(&[b'h', b'i', 0x00, 0xff], 0);
    assert_eq!(r.read_cstring(80)?, "hi");

    // valid multi-byte UTF-8
    let mut r = RBuffer::new(&[0xc3, 0xa9, 0x00], 0);
    assert_eq!(r.read_cstring(80)?, "é");

    // invalid UTF-8 returns Err instead of silently returning ""
    let mut r = RBuffer::new(&[0xff, 0xfe, 0x00], 0);
    let err = r.read_cstring(80).unwrap_err();
    assert!(
        matches!(err, Error::Utf8(_)),
        "expected Error::Utf8, got {err:?}"
    );

    Ok(())
}

#[test]
fn read_array_u8_into() -> Result<()> {
    let refs: Vec<u8> = vec![0, 32, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let mut buffer = RBuffer::new(&refs, 0);
    let mut arr = [0; 13];

    buffer.read_array_u8_into(&mut arr)?;

    assert_eq!(refs.as_slice(), arr);

    Ok(())
}

#[test]
fn read_array_u8() -> Result<()> {
    let refs: Vec<u8> = vec![0, 32, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let mut buffer = RBuffer::new(&refs, 0);

    let arr = buffer.read_array_u8(refs.len())?;

    assert_eq!(refs.as_slice(), arr);

    Ok(())
}

#[test]
fn read_array_i16() -> Result<()> {
    let refs: Vec<i16> = vec![0, 32, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let u8_refs: Vec<u8> = refs.iter().flat_map(|i| i.to_be_bytes().to_vec()).collect();
    let mut buffer = RBuffer::new(&u8_refs, 0);
    let mut arr = [0; 13];
    buffer.read_array_i16_into(&mut arr)?;

    assert_eq!(refs.as_slice(), arr.as_slice());

    Ok(())
}

/// Reading fixed-width types from a truncated buffer must return `Err`,
/// not panic on out-of-range slice indexing.
#[test]
fn rbuffer_truncated_input_returns_error() {
    let buf = [0_u8; 3];

    // read_i32 needs 4 bytes but only 3 are available.
    let mut r = RBuffer::new(&buf, 0);
    let err = r.read_i32().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // read_array_u8 for more bytes than available.
    let mut r = RBuffer::new(&buf, 0);
    let err = r.read_array_u8(10).unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // read_string with a length byte declaring more bytes than available.
    let mut r = RBuffer::new(&[200, b'h', b'i'], 0);
    let err = r.read_string().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // Exactly-at-boundary reads still succeed.
    let mut r = RBuffer::new(&buf, 0);
    assert_eq!(r.read_u8().unwrap(), 0);
}

/// `read_stl_string_member` is the exact mirror of
/// `WBuffer::write_stl_string_member`: it must decode every length class
/// (empty, ASCII, long >254 bytes, multi-byte UTF-8) written by the
/// writer, and reject a stream whose masked count does not cover the
/// consumed block.
#[test]
fn read_stl_string_member_roundtrips_every_length_class() -> Result<()> {
    let cases: [String; 5] = [
        String::new(),
        "hi".to_string(),
        "x".repeat(300),
        "héllo 🚀".to_string(),
        "y".repeat(255),
    ];

    for s in &cases {
        // write with the writer helper
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        w.write_stl_string_member(s).unwrap();
        let bytes = w.buffer();

        // read back with the reader helper
        let mut r = RBuffer::new(&bytes, 0);
        let got = r.read_stl_string_member().unwrap();
        assert_eq!(&got, s, "round-trip of {:?}", &s[..s.len().min(8)]);
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
    }

    Ok(())
}

/// `read_stl_string_member` must reject a corrupt stream: a masked count
/// that does not cover the consumed string block.
#[test]
fn read_stl_string_member_rejects_bad_count() {
    // valid block for "hi" with the count field corrupted (0x40000006
    // instead of 0x40000005): the block consumes 5 bytes but the count
    // declares 6.
    let mut bytes = vec![0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x02, b'h', b'i'];
    let mut r = RBuffer::new(&bytes, 0);
    let err = r.read_stl_string_member().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // also reject a missing 00 0A marker
    bytes = vec![0x40, 0x00, 0x00, 0x05, 0x01, 0x0A, 0x02, b'h', b'i'];
    let mut r = RBuffer::new(&bytes, 0);
    let err = r.read_stl_string_member().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// The `read_stl_vec_*` helpers are the exact mirror of the
/// `write_stl_vec_*` helpers: they must decode every element type and
/// length class (empty, single, multi, extreme values) written by the
/// writer, and reject corrupt streams (bad version, bad count, negative
/// count).
#[test]
fn read_stl_vec_roundtrips_every_element_type() {
    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    w.write_stl_vec_i8(&[-1, 0, 127]).unwrap();
    w.write_stl_vec_u8(&[0, 255]).unwrap();
    w.write_stl_vec_i16(&[-1, 0, 32767]).unwrap();
    w.write_stl_vec_u16(&[0, 65535]).unwrap();
    w.write_stl_vec_i32(&[i32::MIN, 0, i32::MAX]).unwrap();
    w.write_stl_vec_u32(&[0, u32::MAX]).unwrap();
    w.write_stl_vec_i64(&[i64::MIN, 0, i64::MAX]).unwrap();
    w.write_stl_vec_u64(&[0, u64::MAX]).unwrap();
    w.write_stl_vec_f32(&[-1.5, 0.0, f32::MAX]).unwrap();
    w.write_stl_vec_f64(&[-2.5, 0.0, f64::MAX]).unwrap();
    w.write_stl_vec_bool(&[false, true, true, false]).unwrap();
    w.write_stl_vec_string(&[String::new(), "hi".to_string(), "x".repeat(300)])
        .unwrap();
    let bytes = w.buffer();

    let mut r = RBuffer::new(&bytes, 0);
    assert_eq!(r.read_stl_vec_i8().unwrap(), vec![-1, 0, 127]);
    assert_eq!(r.read_stl_vec_u8().unwrap(), vec![0, 255]);
    assert_eq!(r.read_stl_vec_i16().unwrap(), vec![-1, 0, 32767]);
    assert_eq!(r.read_stl_vec_u16().unwrap(), vec![0, 65535]);
    assert_eq!(r.read_stl_vec_i32().unwrap(), vec![i32::MIN, 0, i32::MAX]);
    assert_eq!(r.read_stl_vec_u32().unwrap(), vec![0, u32::MAX]);
    assert_eq!(r.read_stl_vec_i64().unwrap(), vec![i64::MIN, 0, i64::MAX]);
    assert_eq!(r.read_stl_vec_u64().unwrap(), vec![0, u64::MAX]);
    assert_eq!(r.read_stl_vec_f32().unwrap(), vec![-1.5, 0.0, f32::MAX]);
    assert_eq!(r.read_stl_vec_f64().unwrap(), vec![-2.5, 0.0, f64::MAX]);
    assert_eq!(
        r.read_stl_vec_bool().unwrap(),
        vec![false, true, true, false]
    );
    assert_eq!(
        r.read_stl_vec_string().unwrap(),
        vec![String::new(), "hi".to_string(), "x".repeat(300)]
    );
    assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
}

/// The empty-vector framing (`40 00 00 06 00 0A 00 00 00 00`, 10 bytes)
/// must decode to an empty vector for every element type (one fresh
/// buffer per reader, since each read consumes the whole 10-byte block).
#[test]
fn read_stl_vec_empty_header_decodes_empty() {
    let bytes = [0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00];

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_i8().unwrap().is_empty());
    assert_eq!(r.pos() as usize, bytes.len());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_u8().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_i16().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_u16().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_i32().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_u32().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_i64().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_u64().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_f32().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_f64().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_bool().unwrap().is_empty());

    let mut r = RBuffer::new(&bytes, 0);
    assert!(r.read_stl_vec_string().unwrap().is_empty());
    assert_eq!(r.pos() as usize, bytes.len());
}

/// `read_stl_vec_*` must reject corrupt streams: a version field other
/// than `00 0A`, a masked byte count that does not cover the whole block,
/// and a negative element count.
#[test]
fn read_stl_vec_rejects_corrupt_streams() {
    // bad version (0x000B instead of 0x000A)
    let mut bytes = vec![0x40, 0x00, 0x00, 0x06, 0x00, 0x0B, 0x00, 0x00, 0x00, 0x00];
    let mut r = RBuffer::new(&bytes, 0);
    let err = r.read_stl_vec_i32().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // bad byte count (declares 7 instead of 6)
    bytes = vec![0x40, 0x00, 0x00, 0x07, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00];
    let mut r = RBuffer::new(&bytes, 0);
    let err = r.read_stl_vec_i32().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // negative element count (-1)
    bytes = vec![0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut r = RBuffer::new(&bytes, 0);
    let err = r.read_stl_vec_i32().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// A two-primitive test struct for the nested framing tests: the bare
/// member sequence of `marshal` is `code i32` + `pt f32` (8 bytes).
#[derive(Debug, PartialEq, Clone)]
struct SimpleNested {
    code: i32,
    pt: f32,
}

impl crate::Marshaler for SimpleNested {
    fn marshal(&self, w: &mut crate::rbytes::wbuffer::WBuffer) -> crate::rbytes::Result<i64> {
        let beg = w.pos();
        w.write_i32(self.code)?;
        w.write_f32(self.pt)?;
        Ok(w.pos() - beg)
    }
}

/// `read_struct_nested_array_member` must decode the N CONSECUTIVE
/// per-element `WriteClassBuffer` frames written by
/// `write_struct_nested_array_member` (no outer array frame), and reject
/// a corrupt stream (bad per-element count).
#[test]
fn read_struct_nested_array_member_roundtrips_and_rejects_corruption() {
    let elems = [
        SimpleNested { code: 7, pt: 1.5 },
        SimpleNested { code: -1, pt: 0.0 },
    ];

    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    w.write_struct_nested_array_member(&elems).unwrap();
    let bytes = w.buffer();

    let mut r = RBuffer::new(&bytes, 0);
    let got = r
        .read_struct_nested_array_member(2, |r| {
            Ok(SimpleNested {
                code: r.read_i32()?,
                pt: r.read_f32()?,
            })
        })
        .unwrap();
    assert_eq!(got, elems.to_vec());
    assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");

    // corrupt the first element frame's count: the read must fail.
    let mut bad = bytes.clone();
    bad[2] ^= 0x01;
    let mut r = RBuffer::new(&bad, 0);
    let err = r
        .read_struct_nested_array_member(2, |r| {
            Ok(SimpleNested {
                code: r.read_i32()?,
                pt: r.read_f32()?,
            })
        })
        .unwrap_err();
    assert!(matches!(err, Error::Format(_)), "got {err:?}");
}

/// `read_struct_vec_nested_member` must decode the object-wise
/// `[masked count][u16 0x000A][i32 n][per-element frames]` block written
/// by `write_struct_vec_nested_member` (empty and non-empty), and reject
/// a corrupt stream (bad outer count).
#[test]
fn read_struct_vec_nested_member_roundtrips_and_rejects_corruption() {
    // empty vector
    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    w.write_struct_vec_nested_member(&Vec::<SimpleNested>::new())
        .unwrap();
    let bytes = w.buffer();
    let mut r = RBuffer::new(&bytes, 0);
    let got = r
        .read_struct_vec_nested_member(|r| {
            Ok(SimpleNested {
                code: r.read_i32()?,
                pt: r.read_f32()?,
            })
        })
        .unwrap();
    assert!(got.is_empty());
    assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");

    // two elements
    let elems = [
        SimpleNested { code: 7, pt: 1.5 },
        SimpleNested {
            code: -1,
            pt: f32::MAX,
        },
    ];
    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    w.write_struct_vec_nested_member(&elems).unwrap();
    let bytes = w.buffer();
    let mut r = RBuffer::new(&bytes, 0);
    let got = r
        .read_struct_vec_nested_member(|r| {
            Ok(SimpleNested {
                code: r.read_i32()?,
                pt: r.read_f32()?,
            })
        })
        .unwrap();
    assert_eq!(got, elems.to_vec());
    assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");

    // corrupt the outer count: the read must fail.
    let mut bad = bytes.clone();
    bad[2] ^= 0x01;
    let mut r = RBuffer::new(&bad, 0);
    let err = r
        .read_struct_vec_nested_member(|r| {
            Ok(SimpleNested {
                code: r.read_i32()?,
                pt: r.read_f32()?,
            })
        })
        .unwrap_err();
    assert!(matches!(err, Error::Format(_)), "got {err:?}");
}

/// `skip_version` must return an `Err(Error::Format)` instead of an
/// `unimplemented!()` panic when the class version is `<= 1` and the
/// class is known (unsupported legacy framing).
#[test]
fn skip_version_unsupported_returns_error() {
    // version 1 (i16 BE = 0x0001) with a non-empty class name
    let mut r = RBuffer::new(&[0x00, 0x01], 0);
    let err = r.skip_version("TClass").unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // version 0 likewise
    let mut r = RBuffer::new(&[0x00, 0x00], 0);
    let err = r.skip_version("TClass").unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// `skip_version` still accepts the supported framings:
/// version > 1 with any class, and any version with an empty class name.
#[test]
fn skip_version_supported_ok() {
    // version 2 with a non-empty class
    let mut r = RBuffer::new(&[0x00, 0x02], 0);
    r.skip_version("TClass").unwrap();

    // version 0 with an empty class
    let mut r = RBuffer::new(&[0x00, 0x00], 0);
    r.skip_version("").unwrap();

    // version 1 with an empty class: accepted (the class-less
    // legacy framing needs no version handling), consuming only the
    // 2-byte version field.
    let mut r = RBuffer::new(&[0x00, 0x01], 0);
    r.skip_version("").unwrap();
    assert_eq!(r.pos(), 2);

    // Only a NEGATIVE i16 version (high bit set, e.g. 0xC000 = -16384)
    // makes ((version as i64) & kByteCountMask) non-zero: bit 30 of the
    // sign-extended i64 comes from the i16 high bit. Two extra u16 are
    // then consumed (6 bytes total), and an empty class keeps the
    // (version > 1) check satisfied. A positive version such as 0x4000
    // never sets bit 30 and takes the plain path above.
    let mut r = RBuffer::new(&[0xC0, 0x00, 0x01, 0x00, 0x2A, 0x00], 0);
    r.skip_version("").unwrap();
    assert_eq!(r.pos(), 6);
}

/// A version-0 `kNewClassTag` object-any tag (no byte-count mask, hence
/// no version field) is not supported and must return an `Err` instead of
/// hitting a `todo!()`.
#[test]
fn read_object_any_version0_new_class_returns_error() {
    // kNewClassTag = 0xFFFFFFFF, no byte count => vers == 0
    let mut buf = Vec::new();
    buf.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    buf.extend_from_slice(b"TObjString\0");
    // minimal TObjString payload: [u32 byte count][i16 version 1][u8 len][bytes]
    buf.extend_from_slice(&5u32.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.push(2);
    buf.extend_from_slice(b"hi");

    let mut r = RBuffer::new(&buf, 0);
    let err = r.read_object_any_into().unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}
