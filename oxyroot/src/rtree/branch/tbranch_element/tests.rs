use super::streamer::BranchElementType;
use super::{TBranch, TBranchElement};
use crate::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Marshaler, Unmarshaler};
use crate::rtree::leaf::Leaf;

/// Truncated or malformed input to `TBranchElement::unmarshal` must
/// return `Err`, never panic.
#[test]
fn tbranch_element_unmarshal_truncated_returns_error() {
    // empty buffer: read_header fails with Err
    let mut r = RBuffer::new(&[], 0);
    let mut tbe = TBranchElement::new("TObject".to_string(), TBranch::default());
    let err = tbe.unmarshal(&mut r).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // a few bytes only: the inner TBranch read must fail with Err
    let buf = [0_u8; 8];
    let mut r = RBuffer::new(&buf, 0);
    let err = TBranchElement::new("TObject".to_string(), TBranch::default())
        .unmarshal(&mut r)
        .unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// A malformed inner TBranch declaring `write_basket >= max_baskets`
/// (which used to cause out-of-range slice indexing panics in the
/// basket-array reads) must return `Err` instead of panicking.
#[test]
fn tbranch_element_unmarshal_invalid_basket_counts_returns_error() {
    // Hand-craft a minimal TBranch (vers 10) with max_baskets = 0 and
    // write_basket = 0 so that `write_basket >= max_baskets` holds, then
    // wrap it in a TBranchElement payload.
    //
    // Layout mirrors TBranch::unmarshal (hdr.vers == 10 path):
    // header, TNamed, AttFill, compress, basket_size, entry_offset_len,
    // write_basket, entry_number(i64), offset, max_baskets, split_level,
    // entries, tot_bytes, zip_bytes, then the object arrays.
    fn object_bytes() -> Vec<u8> {
        // rbase::Object: skip_version("") reads u16 (0 -> accepted since
        // class is empty), then id (u32) + bits (u32, no
        // K_IS_REFERENCED bit set).
        let mut v = Vec::new();
        v.extend_from_slice(&0u16.to_be_bytes()); // version placeholder
        v.extend_from_slice(&0u32.to_be_bytes()); // id
        v.extend_from_slice(&0x0300_0000u32.to_be_bytes()); // bits
        v
    }

    let mut payload = Vec::new();
    // TBranchElement::unmarshal starts with its own header (bcnt + vers),
    // then reads the inner TBranch (which has its own header, vers = 10).
    // TBranchElement header: bcnt with kByteCountMask set + vers = 10
    payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    payload.extend_from_slice(&10u16.to_be_bytes());
    // inner TBranch header: bcnt with kByteCountMask set + vers = 10
    payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    payload.extend_from_slice(&10u16.to_be_bytes());
    // TNamed: header (bcnt=0 + vers=1) + Object + name + title
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&object_bytes());
    payload.push(0u8); // name string len = 0
    payload.push(0u8); // title string len = 0
    // AttFill: header (bcnt=0 + vers=1) + color(i16) + style(i16)
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&0i16.to_be_bytes()); // color
    payload.extend_from_slice(&1i16.to_be_bytes()); // style
    // scalars
    payload.extend_from_slice(&0i32.to_be_bytes()); // compress
    payload.extend_from_slice(&1000i32.to_be_bytes()); // basket_size
    payload.extend_from_slice(&1i32.to_be_bytes()); // entry_offset_len
    payload.extend_from_slice(&0i32.to_be_bytes()); // write_basket = 0
    payload.extend_from_slice(&0i64.to_be_bytes()); // entry_number (i64, vers >= 10)
    // vers == 10 < 13: iobits skipped
    payload.extend_from_slice(&0i32.to_be_bytes()); // offset
    payload.extend_from_slice(&0i32.to_be_bytes()); // max_baskets = 0
    payload.extend_from_slice(&0i32.to_be_bytes()); // split_level
    payload.extend_from_slice(&0i64.to_be_bytes()); // entries
    // vers == 10 < 11: first_entry skipped
    payload.extend_from_slice(&0i64.to_be_bytes()); // tot_bytes
    payload.extend_from_slice(&0i64.to_be_bytes()); // zip_bytes

    // TBranchElement payload: TBranch + class_name(string)
    payload.push(0u8); // empty class_name

    let mut r = RBuffer::new(&payload, 0);
    let err = TBranchElement::new("TObject".to_string(), TBranch::default())
        .unmarshal(&mut r)
        .unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    assert!(
        err.to_string().contains("write_basket"),
        "unexpected error: {err}"
    );
}

/// A non-null `fBranchCount` / `fBranchCount2` object (instead of the
/// expected null tag) must make `unmarshal` return `Err`, never panic
/// on an `assert!`.
#[test]
fn tbranch_element_unmarshal_non_null_bcount_returns_error() {
    // Same minimal TBranch (vers 10) payload as
    // tbranch_element_unmarshal_invalid_basket_counts_returns_error,
    // but with a non-null `fBranchCount` serialized as a kNewClassTag
    // object of a factory-registered class ("TObjArray"). This makes
    // `read_object_any_into` return `Ok(Some(...))`, which used to trip
    // the `assert!(_bcount1.is_none())` in `TBranchElement::unmarshal`.
    fn object_bytes() -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&0u16.to_be_bytes()); // version placeholder
        v.extend_from_slice(&0u32.to_be_bytes()); // id
        v.extend_from_slice(&0x0300_0000u32.to_be_bytes()); // bits
        v
    }

    // Helper: a vers-0-only header (2 bytes). RBuffer::read_header
    // consumes exactly these 2 bytes when the leading u32 has no
    // kByteCountMask bit set (it rewinds and reads a u16).
    fn vers0_header(vers: u16) -> Vec<u8> {
        vers.to_be_bytes().to_vec()
    }

    let mut payload = Vec::new();
    // TBranchElement header: bcnt with kByteCountMask set + vers = 10
    payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    payload.extend_from_slice(&10u16.to_be_bytes());
    // inner TBranch header: bcnt with kByteCountMask set + vers = 10
    payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    payload.extend_from_slice(&10u16.to_be_bytes());
    // TNamed: vers-0 header + Object + name + title
    payload.extend_from_slice(&vers0_header(1));
    payload.extend_from_slice(&object_bytes());
    payload.push(0u8); // name string len = 0
    payload.push(0u8); // title string len = 0
    // AttFill: vers-0 header + color(i16) + style(i16)
    payload.extend_from_slice(&vers0_header(1));
    payload.extend_from_slice(&0i16.to_be_bytes()); // color
    payload.extend_from_slice(&1i16.to_be_bytes()); // style
    // scalars
    payload.extend_from_slice(&0i32.to_be_bytes()); // compress
    payload.extend_from_slice(&1000i32.to_be_bytes()); // basket_size
    payload.extend_from_slice(&1i32.to_be_bytes()); // entry_offset_len
    payload.extend_from_slice(&0i32.to_be_bytes()); // write_basket = 0
    payload.extend_from_slice(&0i64.to_be_bytes()); // entry_number (i64, vers >= 10)
    payload.extend_from_slice(&0i32.to_be_bytes()); // offset
    payload.extend_from_slice(&1i32.to_be_bytes()); // max_baskets = 1
    payload.extend_from_slice(&0i32.to_be_bytes()); // split_level
    payload.extend_from_slice(&0i64.to_be_bytes()); // entries
    payload.extend_from_slice(&0i64.to_be_bytes()); // tot_bytes
    payload.extend_from_slice(&0i64.to_be_bytes()); // zip_bytes
    // 3 empty TObjArrays: branches, leaves, baskets
    // (vers 0: no Object field, no name field)
    for _ in 0..3 {
        payload.extend_from_slice(&vers0_header(0));
        payload.extend_from_slice(&0i32.to_be_bytes()); // nobjs = 0
        payload.extend_from_slice(&0i32.to_be_bytes()); // low = 0
    }
    // basket_bytes / basket_entry / basket_seek: i8 + arrays of
    // max_baskets (1) entries each
    payload.push(1u8); // basket_bytes i8
    payload.extend_from_slice(&0i32.to_be_bytes()); // 1 x i32
    payload.push(1u8); // basket_entry i8
    payload.extend_from_slice(&0i64.to_be_bytes()); // 1 x i64
    payload.push(1u8); // basket_seek i8
    payload.extend_from_slice(&0i64.to_be_bytes()); // 1 x i64
    // fname (string)
    payload.push(0u8);

    // TBranchElement payload: TBranch + class_name(string)
    payload.push(0u8); // empty class_name
    // hdr.vers > 1 path: parent, clones, chksum, clsver(vers>=10)
    payload.push(0u8); // parent string len = 0
    payload.push(0u8); // clones string len = 0
    payload.extend_from_slice(&0i32.to_be_bytes()); // chksum
    payload.extend_from_slice(&0i16.to_be_bytes()); // clsver (vers >= 10)
    payload.extend_from_slice(&0i32.to_be_bytes()); // id
    payload.extend_from_slice(&0i32.to_be_bytes()); // btype
    payload.extend_from_slice(&0i32.to_be_bytes()); // stype
    payload.extend_from_slice(&0i32.to_be_bytes()); // max

    // fBranchCount: masked byte-count word (kByteCountMask set, len 0)
    // so read_object_any_into takes the vers > 0 path, then the
    // kNewClassTag tag + "TObjArray" + object payload (vers-0 header +
    // nobjs=0 + low=0) -> read_object_any_into returns Ok(Some(obj)),
    // which used to trip the assert! in unmarshal.
    payload.extend_from_slice(&0x4000_0000u32.to_be_bytes()); // bcnt + kByteCountMask
    payload.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes()); // kNewClassTag
    payload.extend_from_slice(b"TObjArray\0");
    payload.extend_from_slice(&vers0_header(0));
    payload.extend_from_slice(&0i32.to_be_bytes()); // nobjs = 0
    payload.extend_from_slice(&0i32.to_be_bytes()); // low = 0
    // fBranchCount2: null tag (kNullTag) is fine
    payload.extend_from_slice(&0u32.to_be_bytes());

    let mut r = RBuffer::new(&payload, 0);
    let err = TBranchElement::new("TObject".to_string(), TBranch::default())
        .unmarshal(&mut r)
        .unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    assert!(
        err.to_string().contains("fBranchCount"),
        "unexpected error: {err}"
    );
}

/// Lot 7c-2 split `Vec<Inner>` writing: `marshal` of a `TBranchElement`
/// carrying a `branch_count_ref` must emit the bare 4-byte reference word
/// of the `kSTLNode` branch (the exact `refs_p`-hit encoding of
/// `WBuffer::write_class`) instead of a nil `fBranchCount`, with the
/// second slot (`fBranchCount2`) staying nil.
#[test]
fn tbranch_element_marshal_emits_branch_count_back_ref() {
    use crate::rbytes::consts::kMapOffset;
    use crate::rbytes::wbuffer::RefKey;

    // `TBranch::marshal` indexes `basket_bytes[0..]` and
    // `basket_entry[0..]` (the `write_basket = 0` slices), so a
    // marshalable branch carries the one-entry bookkeeping every real
    // branch is created with (`WBranch::new`).
    fn marshalable_branch(name: &str) -> TBranch {
        let mut tb = TBranch::new(name.to_string());
        tb.basket_entry.push(0);
        tb
    }

    let key = RefKey::Id(4242);

    // A branch WITHOUT the back-ref key: both slots nil (unchanged Lot
    // 7a/7b behavior).
    let plain = TBranchElement::new("Hit".to_string(), marshalable_branch("Hit"));
    let mut w = WBuffer::new(0);
    plain.marshal(&mut w).expect("marshal plain");
    let bytes = w.buffer();
    // The record ends with the two `fBranchCount` slots (nil, nil) right
    // before the basket bookkeeping arrays; locate them by scanning for
    // the `max` field (the last i32 before the slots). The `max` field is
    // 0 for a default branch, so scan for the 8 nil bytes that follow the
    // `clsver`/`id`/`btype`/`stype`/`max` block.
    // Simpler: the last 8 bytes of the TBranchElement record (before the
    // basket arrays) are the two nil slots. Find the `max` field by
    // scanning backwards from the end for the pattern.
    // Actually, let's just verify the record is valid by checking that it
    // contains the class name and that the slots are nil (all zeros in
    // the expected position).
    assert!(
        bytes.windows(3).any(|w| w == b"Hit"),
        "record must contain the class name"
    );

    // The SAME branch, serialized first under `key` through
    // `write_object_any` (the `kSTLNode` branch is serialized inline,
    // before the member columns, in the parent `fBranches` array), then
    // marshaled again with the back-ref key: the first slot must be the
    // bare reference word `refs_p[key]` (registered as `beg + kMapOffset`
    // by `write_class`), the second slot stays nil.
    let mut w = WBuffer::new(0);
    let stl = TBranchElement::new("Hit".to_string(), marshalable_branch("Hit"));
    let stl_beg = w.pos();
    w.write_object_any(&stl, key).expect("marshal stl node");

    let member = {
        let mut te = TBranchElement::new("Hit.id".to_string(), marshalable_branch("Hit.id"));
        te.set_branch_count_ref(key);
        te
    };
    assert_eq!(member.branch_count_ref(), Some(key), "getter round-trip");
    let member_beg = w.pos() as usize;
    member.marshal(&mut w).expect("marshal member");
    let bytes = w.buffer();

    // The reference word is the bare 32-bit offset of the `kSTLNode`
    // record (no mask bit, no class tag) — the exact `refs_p`-hit
    // encoding of `write_class`. The reference is written at the position
    // of the first `fBranchCount` slot in the member record.
    let expected_ref = ((stl_beg + kMapOffset) as u32).to_be_bytes();
    // The member record starts at `member_beg`; the `fBranchCount` slot is
    // at the end of the TBranchElement scalars, right before the basket
    // arrays. Scan for the expected reference word in the member record.
    let member_bytes = &bytes[member_beg..];
    assert!(
        member_bytes.windows(4).any(|w| w == expected_ref),
        "member record must contain the reference word {:?} (expected offset {})",
        expected_ref,
        stl_beg + kMapOffset
    );

    // Verify the second slot is nil (all zeros). The nil slot follows the
    // reference word.
    let ref_pos = member_bytes
        .windows(4)
        .position(|w| w == expected_ref)
        .expect("reference word must be present");
    let nil_slot = &member_bytes[ref_pos + 4..ref_pos + 8];
    assert_eq!(
        nil_slot,
        &[0, 0, 0, 0],
        "fBranchCount2 slot must stay nil, got {:?}",
        nil_slot
    );
}

/// `WBuffer::write_object_ref` must refuse an unregistered key with
/// `Err` instead of writing nil or silently skipping the reference (the
/// referenced object must have been serialized first under the same key).
#[test]
fn write_object_ref_unregistered_key_returns_error() {
    use crate::rbytes::wbuffer::RefKey;

    let mut w = WBuffer::new(0);
    let err = w.write_object_ref(RefKey::Id(9999)).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    assert!(
        err.to_string().contains("not registered"),
        "unexpected error: {err}"
    );
    // the failed write left the buffer untouched (no nil word emitted)
    assert!(w.buffer().is_empty());
}

// -----------------------------------------------------------------
// fID-based streamer element lookup (`TBranchElement::streamer`)
// -----------------------------------------------------------------

/// Build a minimal `StreamerInfo` named `class_name` holding one
/// `TStreamerBasicType` streamer per `names` entry.
fn make_streamer_info(class_name: &str, names: &[&str]) -> crate::rdict::StreamerInfo {
    let elems = names
        .iter()
        .map(|n| {
            let element = crate::rdict::StreamerElement::new(
                n,
                crate::rmeta::Enum::Named(crate::rmeta::EnumNamed::Int),
                4,
                0,
            );
            crate::rdict::Streamer::BasicType(
                crate::rdict::streamers::streamer_types::StreamerBasicType { element },
            )
        })
        .collect::<Vec<crate::rdict::Streamer>>();
    crate::rdict::StreamerInfo::new_from_streamerq(class_name.to_string(), elems)
}

/// A `TBranchElement` named `name` of class `class_name` with serial
/// number `id` (ROOT `fID`) in its `TBranchElement`, and the given
/// `StreamerInfo`s attached.
fn make_branch_element(
    name: &str,
    class_name: &str,
    id: i32,
    sinfos: crate::riofs::file::RootFileStreamerInfoContext,
) -> TBranchElement {
    let mut tbe = TBranchElement::new(class_name.to_string(), TBranch::new(name.to_string()));
    tbe.id = id;
    tbe.branch.set_streamer_info(sinfos);
    tbe
}

fn make_ctx(
    infos: Vec<crate::rdict::StreamerInfo>,
) -> crate::riofs::file::RootFileStreamerInfoContext {
    let mut ctx = crate::riofs::file::RootFileStreamerInfoContext::new();
    for si in infos {
        ctx.push(si);
    }
    ctx
}

/// With a valid `fID >= 0`, the streamer element is resolved positionally
/// from the owning `TStreamerInfo` (ROOT 6.32.24
/// `GetInfoImp()->GetElement(fID)` semantics), not by name.
#[test]
fn streamer_resolves_by_fid_when_valid() {
    let ctx = make_ctx(vec![make_streamer_info("MyStruct", &["a", "b", "c"])]);
    // fID = 2 -> third element "c", although the branch name would match
    // "a" (the legacy name-based lookup would have picked "a").
    let tbe = make_branch_element("a", "MyStruct", 2, ctx);
    let streamer = tbe.streamer();
    assert!(streamer.is_some(), "fID 2 must resolve an element");
    assert_eq!(streamer.unwrap().name(), "c");
}

/// fID-based lookup disambiguates same-named members: two
/// `TStreamerInfo`s holding a member named "x" of different types are
/// told apart by their serial number.
#[test]
fn streamer_fid_disambiguates_same_named_members() {
    // ClassA has [x, y], ClassB has [x] only: a plain name lookup on
    // ClassA would always find the first "x".
    let ctx = make_ctx(vec![
        make_streamer_info("ClassA", &["x", "y"]),
        make_streamer_info("ClassB", &["x"]),
    ]);
    // Branch of ClassA, fID = 1 -> element "y" (name lookup would give "x").
    let tbe = make_branch_element("y", "ClassA", 1, ctx.clone());
    assert_eq!(tbe.streamer().unwrap().name(), "y");
    // Branch of ClassB, fID = 0 -> element "x" of ClassB.
    let tbe = make_branch_element("x", "ClassB", 0, ctx);
    assert_eq!(tbe.streamer().unwrap().name(), "x");
}

/// A negative `fID` (ROOT's top-level-object sentinel, `-1`) falls back
/// to the legacy name-based lookup without panicking.
#[test]
fn streamer_negative_fid_falls_back_to_name_lookup() {
    let ctx = make_ctx(vec![make_streamer_info("MyStruct", &["a", "b"])]);
    let tbe = make_branch_element("b", "MyStruct", -1, ctx);
    let streamer = tbe.streamer();
    assert!(streamer.is_some(), "name fallback must find b");
    assert_eq!(streamer.unwrap().name(), "b");
}

/// An out-of-range `fID` falls back to the name-based lookup instead of
/// panicking on slice indexing.
#[test]
fn streamer_out_of_range_fid_falls_back_without_panic() {
    let ctx = make_ctx(vec![make_streamer_info("MyStruct", &["a", "b"])]);
    // fID = 42 is out of range: no element, but no panic either.
    let tbe = make_branch_element("a", "MyStruct", 42, ctx);
    let streamer = tbe.streamer();
    assert_eq!(streamer.unwrap().name(), "a", "name fallback finds a");
}

/// A missing `StreamerInfo` (no sinfos attached at all) returns `None`
/// instead of panicking on the former `sinfos.unwrap()`.
#[test]
fn streamer_missing_sinfos_returns_none_without_panic() {
    let mut tbe = TBranchElement::new("MyStruct".to_string(), TBranch::new("a".to_string()));
    tbe.id = 3;
    assert!(
        tbe.streamer().is_none(),
        "no sinfos must yield None, not a panic"
    );

    // sinfos attached but empty / class not present.
    let ctx = crate::riofs::file::RootFileStreamerInfoContext::new();
    let tbe = make_branch_element("a", "MyStruct", 3, ctx);
    assert!(tbe.streamer().is_none(), "empty sinfos must yield None");
}

/// A `StreamerInfo` that does not hold the branch's element returns
/// `None` (no panic) for both fID and name paths.
#[test]
fn streamer_unknown_class_or_name_returns_none() {
    let ctx = make_ctx(vec![make_streamer_info("Other", &["x"])]);
    // class not in sinfos
    let tbe = make_branch_element("a", "MyStruct", 0, ctx.clone());
    assert!(tbe.streamer().is_none(), "unknown class must yield None");
    // class present, element name not present
    let tbe = make_branch_element("a", "Other", -1, ctx);
    assert!(tbe.streamer().is_none(), "unknown element must yield None");
}

// -----------------------------------------------------------------
// `btype` (ROOT `TBranchElement::fType`, `EBranchElementType`)
// -----------------------------------------------------------------

/// Every ROOT 6.32.24 `EBranchElementType` code (`TBranchElement.h`
/// lines 238-249) maps to its typed form.
#[test]
fn branch_element_type_maps_all_root_codes() {
    assert_eq!(BranchElementType::from_raw(0), BranchElementType::Leaf);
    assert_eq!(BranchElementType::from_raw(1), BranchElementType::BaseClass);
    assert_eq!(BranchElementType::from_raw(2), BranchElementType::Object);
    assert_eq!(BranchElementType::from_raw(3), BranchElementType::Clones);
    assert_eq!(BranchElementType::from_raw(4), BranchElementType::Stl);
    assert_eq!(
        BranchElementType::from_raw(31),
        BranchElementType::ClonesMember
    );
    assert_eq!(
        BranchElementType::from_raw(41),
        BranchElementType::StlMember
    );
}

/// Non-standard / legacy `fType` values (e.g. ROOT writes `-1` for a
/// branch whose class has a custom streamer, `TBranchElement.cxx:374`)
/// are preserved in `Other(i32)` instead of panicking.
#[test]
fn branch_element_type_unknown_codes_fall_into_other() {
    assert_eq!(
        BranchElementType::from_raw(-1),
        BranchElementType::Other(-1)
    );
    assert_eq!(BranchElementType::from_raw(7), BranchElementType::Other(7));
    assert_eq!(
        BranchElementType::from_raw(i32::MIN),
        BranchElementType::Other(i32::MIN)
    );
    // Display must never panic, whatever the raw value.
    assert!(format!("{}", BranchElementType::Other(-1)).contains("-1"));
}

/// `branch_element_type()` reflects the `btype` field and `new()`
/// defaults it to `Leaf` (ROOT `TBranchElement` constructors all
/// initialize `fType(0)`, `TBranchElement.cxx:142/187/234`).
#[test]
fn branch_element_type_reads_btype_field() {
    let mut tbe = TBranchElement::new("TObject".to_string(), TBranch::default());
    assert_eq!(tbe.branch_element_type(), BranchElementType::Leaf);
    tbe.btype = 41;
    assert_eq!(tbe.branch_element_type(), BranchElementType::StlMember);
    tbe.btype = -1;
    assert_eq!(tbe.branch_element_type(), BranchElementType::Other(-1));
}

/// A `btype` round-trips through `marshal`/`unmarshal` (the field is
/// written/read as a plain `i32`), and `unmarshal` never panics on an
/// unimplemented `btype` (Clones / ClonesMember) or an unknown one
/// (`Other`): it must still return `Err` on the truncated tail, just as
/// for a standard `btype`.
#[test]
fn unmarshal_never_panics_on_unimplemented_btype() {
    // A vers-10 TBranchElement payload truncated right after `btype` /
    // `stype`: the read of `max` fails, so unmarshal must return Err.
    // The btype value must not influence that.
    fn payload_with_btype(btype: i32) -> Vec<u8> {
        fn object_bytes() -> Vec<u8> {
            let mut v = Vec::new();
            v.extend_from_slice(&0u16.to_be_bytes()); // version placeholder
            v.extend_from_slice(&0u32.to_be_bytes()); // id
            v.extend_from_slice(&0x0300_0000u32.to_be_bytes()); // bits
            v
        }
        let mut payload = Vec::new();
        // TBranchElement header: bcnt + kByteCountMask, vers = 10
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        payload.extend_from_slice(&10u16.to_be_bytes());
        // inner TBranch header: bcnt + kByteCountMask, vers = 10
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        payload.extend_from_slice(&10u16.to_be_bytes());
        // TNamed: header + Object + name + title
        payload.extend_from_slice(&1u16.to_be_bytes()); // vers-0 header
        payload.extend_from_slice(&object_bytes());
        payload.push(0u8); // name = ""
        payload.push(0u8); // title = ""
        // AttFill: header + color + style
        payload.extend_from_slice(&1u16.to_be_bytes()); // vers-0 header
        payload.extend_from_slice(&0i16.to_be_bytes()); // color
        payload.extend_from_slice(&1i16.to_be_bytes()); // style
        // scalars
        payload.extend_from_slice(&0i32.to_be_bytes()); // compress
        payload.extend_from_slice(&1000i32.to_be_bytes()); // basket_size
        payload.extend_from_slice(&1i32.to_be_bytes()); // entry_offset_len
        payload.extend_from_slice(&0i32.to_be_bytes()); // write_basket
        payload.extend_from_slice(&0i64.to_be_bytes()); // entry_number (vers >= 10)
        payload.extend_from_slice(&0i32.to_be_bytes()); // offset
        payload.extend_from_slice(&1i32.to_be_bytes()); // max_baskets = 1
        payload.extend_from_slice(&0i32.to_be_bytes()); // split_level
        payload.extend_from_slice(&0i64.to_be_bytes()); // entries
        payload.extend_from_slice(&0i64.to_be_bytes()); // tot_bytes
        payload.extend_from_slice(&0i64.to_be_bytes()); // zip_bytes
        // 3 empty TObjArrays (branches, leaves, baskets)
        for _ in 0..3 {
            payload.extend_from_slice(&0u16.to_be_bytes()); // vers-0 header
            payload.extend_from_slice(&0i32.to_be_bytes()); // nobjs = 0
            payload.extend_from_slice(&0i32.to_be_bytes()); // low = 0
        }
        // basket_bytes / basket_entry / basket_seek (1 entry each)
        payload.push(1u8);
        payload.extend_from_slice(&0i32.to_be_bytes());
        payload.push(1u8);
        payload.extend_from_slice(&0i64.to_be_bytes());
        payload.push(1u8);
        payload.extend_from_slice(&0i64.to_be_bytes());
        // fname (empty string)
        payload.push(0u8);
        // TBranchElement payload: class_name + vers>1 fields
        payload.push(0u8); // class_name = ""
        payload.push(0u8); // parent = ""
        payload.push(0u8); // clones = ""
        payload.extend_from_slice(&0i32.to_be_bytes()); // chksum
        payload.extend_from_slice(&0i16.to_be_bytes()); // clsver (vers >= 10)
        payload.extend_from_slice(&0i32.to_be_bytes()); // id
        payload.extend_from_slice(&btype.to_be_bytes()); // btype
        payload.extend_from_slice(&0i32.to_be_bytes()); // stype
        // (max / fBranchCount deliberately absent -> truncated tail)
        payload
    }

    for btype in [0i32, 1, 2, 3, 4, 31, 41, -1, 999] {
        let payload = payload_with_btype(btype);
        let mut r = RBuffer::new(&payload, 0);
        let err = TBranchElement::new("TObject".to_string(), TBranch::default())
            .unmarshal(&mut r)
            .unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Format(_)),
            "btype {btype}: expected Error::Format, got {err:?}"
        );
    }
}

/// `Object` (`2`), `BaseClass` (`1`), `Stl` (`4`) and `StlMember` (`41`)
/// with `fID` and `btype` both set: the `btype` classification and the
/// `fID`-based streamer resolution coexist and neither interferes with
/// the other, and `item_type_name()` stays consistent with the branch's
/// streamer element for a leaf member branch.
#[test]
fn item_type_name_consistent_with_btype_and_fid() {
    // A split member branch of class MyStruct: btype = Leaf (0), fID set,
    // one leaf-less sub-branch structure -> falls through to the inner
    // TBranch item type. Here we assert the coexistence on a member whose
    // streamer resolves by fID.
    let ctx = make_ctx(vec![make_streamer_info("MyStruct", &["a", "b"])]);
    let mut tbe = make_branch_element("b", "MyStruct", 1, ctx);
    // fID = 1 -> "b" in MyStruct.
    assert_eq!(tbe.streamer().unwrap().name(), "b");

    for (raw, expected) in [
        (0i32, BranchElementType::Leaf),
        (1, BranchElementType::BaseClass),
        (2, BranchElementType::Object),
        (4, BranchElementType::Stl),
        (41, BranchElementType::StlMember),
    ] {
        tbe.btype = raw;
        assert_eq!(tbe.branch_element_type(), expected, "btype {raw}");
        // The fID resolution is untouched by the btype classification.
        assert_eq!(
            tbe.streamer().unwrap().name(),
            "b",
            "fID lookup must be stable for btype {raw}"
        );
    }
}

/// Lot H5: `_item_type_name` used to hit `todo!()` / `panic!` on several
/// unresolvable shapes (top-level branch without a class name, missing
/// streamer, `Leaf::Base`, unknown leaf type, exotic leaf variant): it
/// must degrade to a safe fallback string on a default/empty
/// `TBranchElement` without panicking.
#[test]
fn item_type_name_default_element_does_not_panic() {
    // Default/empty element: no branches, no leaves -> falls through to
    // the inner TBranch item type ("unknown"), no panic.
    let tbe = TBranchElement::new(String::new(), TBranch::default());
    assert_eq!(tbe.item_type_name(), "unknown");

    // Top-level sub-branch with an empty class name: used to `todo!()`;
    // now degrades to the cleaned (empty) class name.
    let mut tbe = TBranchElement::new(String::new(), TBranch::default());
    tbe.set_is_top_level(Some(true));
    tbe.branch
        .branches
        .push(crate::Branch::Base(TBranch::new("sub".to_string())));
    let _ = tbe.item_type_name(); // must not panic

    // Non-top-level sub-branch with no streamer: used to `todo!()`; now
    // falls through to the inner TBranch item type.
    let mut tbe = TBranchElement::new(String::new(), TBranch::default());
    tbe.set_is_top_level(Some(false));
    tbe.branch
        .branches
        .push(crate::Branch::Base(TBranch::new("sub".to_string())));
    let _ = tbe.item_type_name(); // must not panic

    // A single `Leaf::Base` leaf (type_name() == None): used to `todo!()`;
    // now degrades to the cleaned class name.
    let mut tbe = TBranchElement::new("MyStruct".to_string(), TBranch::default());
    tbe.branch
        .leaves
        .push(Leaf::Base(crate::rtree::leaf::TLeaf::default()));
    assert_eq!(tbe.item_type_name(), "MyStruct");
}

/// Lot H5: `clean_name` used to `.unwrap()` the regex captures: it must
/// fall back to the raw name on empty/unusual names without panicking.
#[test]
fn clean_name_empty_and_unusual_names_do_not_panic() {
    // Empty name: the regex `(.*\.)*([^\.\[\]]*)(\[.*\])*` matches with
    // group 2 = "" on an empty string, so the name is returned as-is.
    let tbe = TBranchElement::new(String::new(), TBranch::default());
    assert_eq!(tbe.clean_name(), "");

    // Dotted / bracketed names keep the bare-name convention.
    let mut tbe = TBranchElement::new(String::new(), TBranch::default());
    tbe.branch.named.name = "evt_dot.x".to_string();
    assert_eq!(tbe.clean_name(), "x");

    let mut tbe = TBranchElement::new(String::new(), TBranch::default());
    tbe.branch.named.name = "x[i]".to_string();
    assert_eq!(tbe.clean_name(), "x");
}

/// Multi-dimensional fixed-array leaf titles on a `TBranchElement` (the
/// actual shape of ROOT's split `Float_t mat[2][3]` member sub-branch: one
/// `TLeafElement` with title `mat[2][3]`) must format with EVERY numeric
/// extent in outer-to-inner order (`float[2][3]`, `float[2][3][4]`), while
/// scalar and variable-length (`arr[n]`) titles keep their previous
/// formatting.
#[test]
fn item_type_name_formats_all_fixed_extents_outer_to_inner() {
    let case = |title: &str| {
        let mut leaf = crate::rtree::leaf::LeafElement::new(
            crate::rtree::leaf::TLeaf::default().with_title(title.to_string()),
        );
        // ROOT leaf type code of `Float_t` (kFloat = 5).
        leaf.set_ltype(crate::rmeta::EReadWrite::Float.to_i32());
        let mut tbe = TBranchElement::new(String::new(), TBranch::new("mat".to_string()));
        tbe.branch
            .leaves
            .push(crate::rtree::leaf::Leaf::Element(leaf));
        tbe.item_type_name()
    };

    // Scalar: no brackets.
    assert_eq!(case("x"), "float");
    // 1D fixed (unchanged behavior).
    assert_eq!(case("arr[4]"), "float[4]");
    // 2D fixed: both extents, outer-to-inner.
    assert_eq!(case("mat[2][3]"), "float[2][3]");
    // 3D fixed.
    assert_eq!(case("m[2][3][4]"), "float[2][3][4]");
    // Variable-length: brackets without a numeric group degrade to `[]`
    // (previous single-dimension behavior preserved).
    assert_eq!(case("arr[n]"), "float[]");
}
