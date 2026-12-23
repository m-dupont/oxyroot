use super::base::LeafCount;
use super::*;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Marshaler, MarshallerKind, Unmarshaler};
use crate::rtree::branch::TBranch;

/// Lot H5: `Leaf::rversion` used to hit `todo!()`: it must delegate to
/// each variant's `RVersioner` implementation without panicking.
#[test]
fn leaf_rversion_delegates_to_variants() {
    use crate::rbytes::RVersioner;

    assert_eq!(Leaf::Base(TLeaf::default()).rversion(), crate::rvers::Leaf);
    assert_eq!(
        Leaf::Element(LeafElement::new(TLeaf::default())).rversion(),
        crate::rvers::LeafElement
    );
    assert_eq!(
        Leaf::I(LeafI::new(TLeaf::default())).rversion(),
        crate::rvers::LeafI
    );
    assert_eq!(
        Leaf::S(LeafS::new(TLeaf::default())).rversion(),
        crate::rvers::LeafS
    );
    assert_eq!(
        Leaf::L(LeafL::new(TLeaf::default())).rversion(),
        crate::rvers::LeafL
    );
    assert_eq!(
        Leaf::B(LeafB::new(TLeaf::default())).rversion(),
        crate::rvers::LeafB
    );
    assert_eq!(
        Leaf::D(LeafD::new(TLeaf::default())).rversion(),
        crate::rvers::LeafD
    );
    assert_eq!(
        Leaf::F(LeafF::new(TLeaf::default())).rversion(),
        crate::rvers::LeafF
    );
    assert_eq!(
        Leaf::O(LeafO::new(TLeaf::default())).rversion(),
        crate::rvers::LeafO
    );
    assert_eq!(
        Leaf::C(LeafC::new(TLeaf::default())).rversion(),
        crate::rvers::LEAF_C
    );
}

/// Lot H5: `Leaf::type_name` used to `.unwrap()` the `Option<bool>` from
/// `unsigned()`: it must work for signed and unsigned variants without
/// panicking.
#[test]
fn leaf_type_name_signed_and_unsigned() {
    assert_eq!(
        Leaf::I(LeafI::new(TLeaf::default())).type_name(),
        Some("int32_t")
    );
    assert_eq!(
        Leaf::I(LeafI::new(TLeaf::default().with_unsigned(true))).type_name(),
        Some("uint32_t")
    );
    assert_eq!(
        Leaf::S(LeafS::new(TLeaf::default())).type_name(),
        Some("int16_t")
    );
    assert_eq!(
        Leaf::S(LeafS::new(TLeaf::default().with_unsigned(true))).type_name(),
        Some("uint16_t")
    );
    assert_eq!(
        Leaf::B(LeafB::new(TLeaf::default())).type_name(),
        Some("int8_t")
    );
    assert_eq!(
        Leaf::B(LeafB::new(TLeaf::default().with_unsigned(true))).type_name(),
        Some("uint8_t")
    );
    assert_eq!(
        Leaf::L(LeafL::new(TLeaf::default())).type_name(),
        Some("int64_t")
    );
    assert_eq!(
        Leaf::L(LeafL::new(TLeaf::default().with_unsigned(true))).type_name(),
        Some("uint64_t")
    );
    assert_eq!(
        Leaf::D(LeafD::new(TLeaf::default())).type_name(),
        Some("double")
    );
    assert_eq!(
        Leaf::F(LeafF::new(TLeaf::default())).type_name(),
        Some("float")
    );
    assert_eq!(
        Leaf::O(LeafO::new(TLeaf::default())).type_name(),
        Some("bool")
    );
    assert_eq!(
        Leaf::C(LeafC::new(TLeaf::default())).type_name(),
        Some("char*")
    );
    // Base / Element arms keep returning None (no panic).
    assert_eq!(Leaf::Base(TLeaf::default()).type_name(), None);
    assert_eq!(
        Leaf::Element(LeafElement::new(TLeaf::default())).type_name(),
        None
    );
}

/// Lot H5: `Leaf::try_new` used to hit `unimplemented!("ty = {}", tys)`
/// via `make_leaf`: it must now return `Err(Error::Unsupported)` for an
/// unsupported Rust type without panicking.
#[test]
fn leaf_try_new_supported_and_unsupported_types() {
    let b = TBranch::new("i".to_string());

    // Supported primitive: Ok with the expected leaf variant.
    let leaf = Leaf::try_new::<i32>(&b).expect("i32 leaf must build");
    assert!(matches!(leaf, Leaf::I(_)));
    let leaf = Leaf::try_new::<String>(&b).expect("String leaf must build");
    assert!(matches!(leaf, Leaf::C(_)));

    // Unsupported type name: Err(Unsupported), never a panic. (A manual
    // `Marshaler` whose `type_name` is not a known leaf Rust type
    // exercises the `make_leaf` fallback.)
    struct Weird;
    impl Marshaler for Weird {
        fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
            Ok(0)
        }
        fn kind() -> MarshallerKind
        where
            Self: Sized,
        {
            // Route through the `Primitive` arm so the test reaches the
            // `make_leaf` fallback for the unknown Rust type name.
            MarshallerKind::Primitive
        }
    }
    let err = Leaf::try_new::<Weird>(&b).unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "expected Error::Unsupported, got {err:?}"
    );
}

/// Truncated or malformed input to `TLeaf::unmarshal` must return `Err`,
/// never panic.
#[test]
fn tleaf_unmarshal_truncated_returns_error() {
    // empty buffer: read_header fails with Err
    let mut r = RBuffer::new(&[], 0);
    let err = TLeaf::default().unmarshal(&mut r).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // a few bytes only: the TNamed sub-object read must fail with Err
    let buf = [0_u8; 8];
    let mut r = RBuffer::new(&buf, 0);
    let err = TLeaf::default().unmarshal(&mut r).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// `TLeaf::marshal` with a `count` set used to hit `todo!()`: it must now
/// return `Err`.
#[test]
fn tleaf_marshal_with_count_returns_error() {
    let tleaf = TLeaf {
        count: Some(LeafCount {
            name: "n".to_string(),
        }),
        ..Default::default()
    };

    let mut w = WBuffer::new(0);
    let err = tleaf.marshal(&mut w).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    assert!(err.to_string().contains("count"), "unexpected error: {err}");
}

/// `Leaf::marshal` for `Leaf::Base` used to hit `todo!()`: it must now
/// return `Err`.
#[test]
fn leaf_marshal_base_returns_error() {
    let leaf = Leaf::Base(TLeaf::default());
    let mut w = WBuffer::new(0);
    let err = leaf.marshal(&mut w).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// `Leaf::write_to_buffer` for `Leaf::Base` used to hit `todo!()`: it must
/// now return `Err`.
#[test]
fn leaf_write_to_buffer_base_returns_error() {
    let mut leaf = Leaf::Base(TLeaf::default());
    let value = 42i32;
    let mut w = WBuffer::new(0);
    let err = leaf.write_to_buffer(&mut w, &value).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// `leaf_dim` parses the FIXED dimensions of a leaf title in
/// outer-to-inner order: scalar -> `None`, 1D -> `[N]`, 2D/3D -> the full
/// extent list, variable-length (`[n]`) -> `None`.
#[test]
fn leaf_dim_parses_fixed_extents_outer_to_inner() {
    // Scalar: no bracket group at all.
    assert_eq!(leaf_dim("x"), None);
    // 1D fixed.
    assert_eq!(leaf_dim("arr[3]"), Some(vec![3]));
    // 2D fixed (outer-to-inner, like the C/ROOT declaration `mat[2][3]`).
    assert_eq!(leaf_dim("mat[2][3]"), Some(vec![2, 3]));
    // 3D fixed.
    assert_eq!(leaf_dim("m[2][3][4]"), Some(vec![2, 3, 4]));
    // Variable-length: bracket content references a counter leaf.
    assert_eq!(leaf_dim("arr[n]"), None);
    // Mixed: a non-numeric group after a numeric one is never silently
    // parsed as fixed.
    assert_eq!(leaf_dim("mat[2][n]"), None);
    // Empty / degenerate inputs.
    assert_eq!(leaf_dim(""), None);
    assert_eq!(leaf_dim("[]"), None);
}
