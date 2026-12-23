use crate::rbytes::RVersioner;
use crate::rdict::streamers::streamer_types::{
    StreamerBase, StreamerBasicPointer, StreamerBasicType, StreamerObject, StreamerObjectAny,
    StreamerObjectPointer, StreamerSTL, StreamerSTLstring, StreamerString,
};
use crate::rdict::{Streamer, StreamerElement, StreamerInfo};
use crate::rmeta::{Enum, EnumNamed};
use crate::rvers;

/// Build a `StreamerElement` for a streamer-variant test: name + type.
fn element(name: &str, etype: Enum, esize: i32) -> StreamerElement {
    let mut element = StreamerElement::new(name, etype, esize, 0);
    element.ename = "x".to_string();
    element
}

/// `Streamer::rversion()` must return the exact `rvers::STREAMER_*`
/// `ClassDef` version for every one of the 9 `Streamer` enum variants,
/// without panicking. In particular `STLstring` reports
/// `rvers::STREAMER_STLSTRING` (2) directly and NOT the version of the
/// wrapped `TStreamerSTL` (3), which is the `TStreamerSTLstring`
/// `ClassDef` version.
#[test]
fn rversion_matches_root_classdef_versions() {
    let string = Streamer::String(StreamerString {
        element: element("fS", Enum::Named(EnumNamed::TString), 4),
    });
    assert_eq!(string.rversion(), rvers::STREAMER_STRING);

    let stlstring = Streamer::STLstring(StreamerSTLstring {
        streamer_stl: StreamerSTL {
            element: element("v", Enum::Named(EnumNamed::Stl), 24),
            vtype: crate::rmeta::ESTLType::STLvector,
            ctype: Enum::Named(EnumNamed::Object),
        },
    });
    assert_eq!(stlstring.rversion(), rvers::STREAMER_STLSTRING);
    assert_ne!(stlstring.rversion(), rvers::STREAMER_STL);

    let basic = Streamer::BasicType(StreamerBasicType {
        element: element("fB", Enum::Named(EnumNamed::Int), 4),
    });
    assert_eq!(basic.rversion(), rvers::STREAMER_BASIC_TYPE);

    let basic_pointer = Streamer::BasicPointer(StreamerBasicPointer {
        element: element("fP", Enum::Named(EnumNamed::Counter), 4),
        cvers: 1,
        cname: "n".to_string(),
        ccls: "T".to_string(),
    });
    assert_eq!(basic_pointer.rversion(), rvers::STREAMER_BASIC_POINTER);

    let object_any = Streamer::ObjectAny(StreamerObjectAny {
        element: element("fA", Enum::Named(EnumNamed::Any), 8),
    });
    assert_eq!(object_any.rversion(), rvers::STREAMER_OBJECT_ANY);

    let stl = Streamer::Stl(StreamerSTL {
        element: element("v", Enum::Named(EnumNamed::Stl), 24),
        vtype: crate::rmeta::ESTLType::STLvector,
        ctype: Enum::Named(EnumNamed::Object),
    });
    assert_eq!(stl.rversion(), rvers::STREAMER_STL);

    let base = Streamer::Base(StreamerBase {
        element: element("TObject", Enum::Named(EnumNamed::Base), 0),
        vbase: 1,
    });
    assert_eq!(base.rversion(), rvers::STREAMER_BASE);

    let object = Streamer::Object(StreamerObject {
        element: element("fO", Enum::Named(EnumNamed::Object), 8),
    });
    assert_eq!(object.rversion(), rvers::STREAMER_OBJECT);

    let object_pointer = Streamer::ObjectPointer(StreamerObjectPointer {
        element: element("fOP", Enum::Named(EnumNamed::ObjectP), 8),
    });
    assert_eq!(object_pointer.rversion(), rvers::STREAMER_OBJECT_POINTER);
}

/// The 9 `rvers` constants are pairwise distinct except where ROOT
/// reuses a version (STREAMER_BASE == STREAMER_STL == 3; the version-2
/// family is intentionally shared by ROOT's `ClassDef` versions).
#[test]
fn stl_and_stlstring_versions_differ() {
    assert_eq!(rvers::STREAMER_BASE, 3);
    assert_eq!(rvers::STREAMER_STL, 3);
    assert_eq!(rvers::STREAMER_STLSTRING, 2);
    assert_eq!(rvers::STREAMER_STRING, 2);
    assert_ne!(rvers::STREAMER_STLSTRING, rvers::STREAMER_STL);
}

/// Write the on-disk `TStreamerInfo` payload (everything after the
/// version header: TNamed, fCheckSum, fClassVersion, fElements) with the
/// oxyroot writer, then patch the 2-byte version field at offset 6 to
/// `vers` and return the full buffer. The byte count written by
/// `set_header` covers the payload only, exactly like ROOT's
/// `TBufferFile::WriteVersion` + `SetByteCount`.
fn streamer_info_record(vers: i16) -> Vec<u8> {
    use crate::rbytes::Marshaler;

    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    // Version header: 4 bytes of (patched-later) byte count + 2 bytes
    // of version. `marshal` writes the header itself; overwrite the
    // version bytes afterwards.
    let mut si = StreamerInfo::new("vector<int>", 9976712, 6);
    // Distinct, non-colliding ids: `StreamerInfo::marshal` registers the
    // fElements array under `RefKey::Id(self.id)` and `Streamers::marshal`
    // writes each element under `RefKey::Id(element.id)`; if both were 0
    // the element write would hit the `refs_p` entry of the array itself
    // and emit a forward reference instead of a new-class record (the
    // production path avoids this by assigning ids from the global atomic
    // `db::ID`, see `rdict/streamers/db.rs`).
    si.id = crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut elem = element("This", Enum::Named(EnumNamed::Stl), 24);
    elem.id = crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    si.elems.push(Streamer::Stl(StreamerSTL {
        element: elem,
        vtype: crate::rmeta::ESTLType::STLvector,
        ctype: Enum::Named(EnumNamed::Object),
    }));
    si.marshal(&mut w).unwrap();
    let mut buf = w.buffer();
    // Bytes 4..6 hold the version (bytes 0..4 hold the byte count).
    buf[4..6].copy_from_slice(&(vers as u16).to_be_bytes());
    buf
}

/// `StreamerInfo::unmarshal` must accept version 9 (ROOT 6.32.24,
/// `ClassDefOverride(TStreamerInfo, 9)`) and version 10 (ROOT 6.40.06,
/// `ClassDefOverride(TStreamerInfo, 10)`), which share the exact same
/// on-disk layout (TNamed, fCheckSum, fClassVersion, fElements — see
/// `TStreamerInfo::Streamer` in both ROOT sources), and must validate
/// the header byte count (`r.check_header`).
#[test]
fn streamer_info_unmarshal_accepts_v9_and_v10() {
    for vers in [rvers::STREAMER_INFO, rvers::STREAMER_INFO_MAX_READ] {
        let buf = streamer_info_record(vers);
        let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
        let mut si = StreamerInfo::default();
        crate::rbytes::Unmarshaler::unmarshal(&mut si, &mut r).unwrap();
        use crate::root::traits::Named;
        assert_eq!(si.name(), "vector<int>");
        assert_eq!(si.clsver(), 6);
        assert_eq!(si.chksum(), 9976712);
        assert_eq!(si.elems.list.len(), 1, "one streamer element");
        assert_eq!(r.pos() as usize, buf.len(), "all bytes consumed");
    }
}

/// A `TStreamerInfo` record at version 11 (beyond
/// `rvers::STREAMER_INFO_MAX_READ`) must be rejected with
/// `VersionTooHigh`, never silently misparsed.
#[test]
fn streamer_info_unmarshal_rejects_v11() {
    let buf = streamer_info_record(rvers::STREAMER_INFO_MAX_READ + 1);
    let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
    let mut si = StreamerInfo::default();
    let err = crate::rbytes::Unmarshaler::unmarshal(&mut si, &mut r).unwrap_err();
    match err {
        crate::rbytes::Error::VersionTooHigh {
            class,
            version_read,
            max_expected,
        } => {
            assert_eq!(class, "TStreamerInfo");
            assert_eq!(version_read, 11);
            assert_eq!(max_expected, rvers::STREAMER_INFO_MAX_READ);
        }
        other => panic!("expected VersionTooHigh, got {other:?}"),
    }
}

/// `StreamerInfo::marshal` must keep writing version 9
/// (`rvers::STREAMER_INFO`), the ROOT 6.32.24 `ClassDef` version, so
/// files written by oxyroot stay readable by ROOT 6.26-6.32 (and 6.40.06
/// reads v9 cleanly too: the on-disk layout is unchanged since v2).
#[test]
fn streamer_info_marshal_writes_v9() {
    use crate::rbytes::Marshaler;

    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    let si = StreamerInfo::new("vector<int>", 9976712, 6);
    si.marshal(&mut w).unwrap();
    let buf = w.buffer();
    assert_eq!(
        u16::from_be_bytes([buf[4], buf[5]]),
        rvers::STREAMER_INFO as u16,
        "written TStreamerInfo version must stay 9"
    );
}

/// `Streamer::try_from` must return `Err(rbytes::Error::Format)` for a
/// factory object whose class is not a `TStreamer*` variant (here a
/// `TNamed`), never panic: the unknown-class arm reports the class name.
#[test]
fn streamer_try_from_unknown_class_returns_error() {
    let named: Box<dyn crate::rtypes::factory::FactoryItemRead> =
        Box::new(crate::rbase::Named::default());
    let err = Streamer::try_from(named).unwrap_err();
    match err {
        crate::rbytes::Error::Format(msg) => {
            assert!(
                msg.contains("TNamed"),
                "error must report the unknown class, got `{msg}`"
            );
        }
        other => panic!("expected Misc error, got {other:?}"),
    }
}

/// A `TStreamerInfo` payload whose `fElements` object-any slot is a null
/// pointer (`kNullTag`) must be rejected with `Err(rbytes::Error::Format)`
/// instead of panicking on the former `.expect("something is wrong")`.
#[test]
fn streamer_info_unmarshal_null_elements_returns_error() {
    use crate::root::traits::Object;

    // Write only the TStreamerInfo payload up to (and excluding)
    // fElements, then append a null-object-any tag (kNullTag = 0 with the
    // high byte count bit set, exactly what RBuffer::write_object_nil
    // emits for an object-any slot).
    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    let mut si = StreamerInfo::new("Bad", 0, 0);
    si.id = crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let hdr = w
        .write_header(
            si.class(),
            <StreamerInfo as crate::rbytes::RVersioner>::rversion(&si),
        )
        .unwrap();
    w.write_object(&si.named).unwrap();
    w.write_u32(si.chksum).unwrap();
    w.write_i32(si.clsver).unwrap();
    w.write_object_nil().unwrap();
    w.set_header(hdr).unwrap();
    let buf = w.buffer();

    let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
    let mut si = StreamerInfo::default();
    let err = crate::rbytes::Unmarshaler::unmarshal(&mut si, &mut r).unwrap_err();
    match err {
        crate::rbytes::Error::Format(msg) => {
            assert!(
                msg.contains("null fElements"),
                "error must report the null fElements, got `{msg}`"
            );
        }
        other => panic!("expected Misc error, got {other:?}"),
    }
}

/// `Visitor::visit` must return `Err(rdict::Error::Unsupported)` — never
/// panic — both when the recursion depth limit is reached and when a
/// `Streamer::Stl` carries a non-vector STL container type (`STLmap`).
#[test]
fn visitor_depth_limit_and_unsupported_stl_return_error() {
    // Depth limit: visit at depth == 10 must return Unsupported.
    let stl = Streamer::Stl(StreamerSTL {
        element: element("v", Enum::Named(EnumNamed::Stl), 24),
        vtype: crate::rmeta::ESTLType::STLvector,
        ctype: Enum::Named(EnumNamed::Object),
    });
    let mut visitor = crate::rdict::Visitor::new(|_depth, _se| {});
    let err = visitor.visit(10, &stl).unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "expected Unsupported at the depth limit, got {err:?}"
    );
    assert!(err.to_string().contains("depth limit"));

    // Unsupported STL container type: STLmap must return Unsupported.
    let stl_map = Streamer::Stl(StreamerSTL {
        element: element("m", Enum::Named(EnumNamed::Stl), 48),
        vtype: crate::rmeta::ESTLType::STLmap,
        ctype: Enum::Named(EnumNamed::Object),
    });
    let mut visitor = crate::rdict::Visitor::new(|_depth, _se| {});
    let err = visitor.visit(0, &stl_map).unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "expected Unsupported for STLmap, got {err:?}"
    );
    assert!(err.to_string().contains("STLmap"));
}

/// A `TStreamerElement` record at version 1 must be rejected with
/// `Err(rbytes::Error::Format)` (ROOT v1 uses `ReadStaticArray` for
/// `fMaxIndex`, a different on-disk encoding) instead of panicking.
#[test]
fn streamer_element_unmarshal_v1_returns_error() {
    use crate::rbytes::Marshaler;

    // Marshal a version-4 element, then patch the version field to 1.
    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    let elem = element("fI", Enum::Named(EnumNamed::Int), 4);
    elem.marshal(&mut w).unwrap();
    let mut buf = w.buffer();
    // Bytes 4..6 hold the version.
    buf[4..6].copy_from_slice(&1u16.to_be_bytes());

    let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
    let mut decoded = StreamerElement::default();
    let err = crate::rbytes::Unmarshaler::unmarshal(&mut decoded, &mut r).unwrap_err();
    match err {
        crate::rbytes::Error::Format(msg) => {
            assert!(
                msg.contains("version 1"),
                "error must report the unsupported version 1, got `{msg}`"
            );
        }
        other => panic!("expected Misc error, got {other:?}"),
    }
}

/// A `TStreamerElement` record at version 3 must round-trip its
/// `fXmin`/`fXmax`/`fFactor` range (three consecutive f64 values, see
/// ROOT 6.40.06 `TStreamerElement::Streamer`), the unmarshal side being
/// the exact inverse of the marshal side.
#[test]
fn streamer_element_unmarshal_v3_roundtrip() {
    use crate::rbytes::Marshaler;

    // Marshal at the default version (rvers::STREAMER_ELEMENT == 4),
    // which writes no range; patch the version down to 3 and append the
    // three f64 range values the v3 reader expects. The header byte
    // count (bytes 0..4, big-endian payload length) must be updated to
    // include the 24 appended bytes or `check_header` rejects the
    // truncated record.
    let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
    let mut elem = element("fR", Enum::Named(EnumNamed::Float), 4);
    elem.named = elem.named.with_title(String::new());
    elem.marshal(&mut w).unwrap();
    let mut buf = w.buffer();
    buf[4..6].copy_from_slice(&3u16.to_be_bytes());
    let payload_len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize + 24;
    buf[0..4].copy_from_slice(&(payload_len as u32).to_be_bytes());
    for v in [1.5f64, 9.25, 32.0] {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
    let mut decoded = StreamerElement::default();
    crate::rbytes::Unmarshaler::unmarshal(&mut decoded, &mut r).unwrap();
    assert_eq!(decoded.xmin, 1.5);
    assert_eq!(decoded.xmax, 9.25);
    assert_eq!(decoded.factor, 32.0);
    assert_eq!(r.pos() as usize, buf.len(), "all bytes consumed");
}
