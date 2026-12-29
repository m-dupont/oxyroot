// Marshaler metadata and traits (pure code motion).

use super::{Error, Result, WBuffer};
use crate::error::{VersionTooHighError, VersionTooLowError};
use crate::rbytes::rbuffer::RBuffer;
use std::any::type_name;

/// RVersioner is the interface implemented by an object that
/// can tell the ROOT system what is its current version.
pub(crate) trait RVersioner {
    fn rversion(&self) -> i16;
}

/// StreamerInfoContext defines the protocol to retrieve a ROOT STREAMER_INFO
/// metadata type by name.
pub(crate) trait StreamerInfoContext {}

/// Trait that permits reading a type from an ROOT file.
///
/// Examples of types that implement this:
///
/// * Primitive integers, floats, etc
/// * Owned byte containers (`Vec<T>`, `HashMap<K,V>`, `HashSet<K>`)
pub trait Unmarshaler {
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()>;

    /// Fixed wire size in bytes when this type can be decoded directly from a
    /// contiguous big-endian slice in a `RegularSized` basket without
    /// constructing an [`RBuffer`] per element.
    ///
    /// `None` (the default) means the type has no fixed-width big-endian
    /// representation and must go through [`Unmarshaler::unmarshal`]; the
    /// fixed-size primitives (`i8`..`u64`, `f32`, `f64`, `bool`) override it
    /// with their `size_of` so [`Branch::as_iter`](crate::Branch::as_iter)
    /// can decode contiguous `RegularSized` basket payloads slice-wise.
    ///
    /// Exposed as an associated function (not an associated `const`) with a
    /// `Self: Sized` bound because `Unmarshaler` flows into the
    /// `dyn`-compatible `FactoryItemRead` trait set
    /// (`crate::rtypes::factory`): associated consts break `dyn`
    /// compatibility, while `Sized`-bounded items do not (same exemption as
    /// [`Unmarshaler::class_name`]).
    #[inline]
    fn fixed_wire_size() -> Option<usize>
    where
        Self: Sized,
    {
        None
    }

    /// Decode a single value from an exact-sized big-endian slice of length
    /// [`Self::fixed_wire_size`].
    ///
    /// Returns `None` when the type does not support fixed-size decoding
    /// (the default) or when `bytes.len()` does not match
    /// [`Self::fixed_wire_size`]; callers then fall back to
    /// [`Unmarshaler::unmarshal`] with an [`RBuffer`]. Implementations must
    /// produce the exact same value as [`Unmarshaler::unmarshal`] on the same
    /// bytes.
    #[inline]
    fn decode_fixed(_bytes: &[u8]) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }

    /// Returns the kind of the type as C++ typename. Used to check if the type is supported.
    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        None
    }
}
#[derive(Debug, PartialEq)]
pub enum MarshallerKindStd {
    Vector { class_name: String },
}

/// Element type of a 1D `Vec<T>` struct field, carrying the exact ROOT
/// `TStreamerSTL` metadata ROOT 6.40.06 writes for a `std::vector<T>` data
/// member (verified empirically, see the `make_struct_streamer_info` tests):
///
/// * `root_type` is the canonical C++ element type name ROOT folds into the
///   `TStreamerInfo` checksum inside `vector<...>` (e.g. `signed char`,
///   `unsigned short`, `long`, `unsigned long`, `bool`, `string`) — NOT the
///   Rust/cstdint spelling;
/// * `ctype` is the ROOT `TStreamerSTL::fCtype` (the `TDataType` code of the
///   element type, or `kObject` = 61 for `string`);
/// * `esize` is the element size in bytes (1 for `vector<bool>`, which ROOT
///   stores one byte per element, NOT bit-packed);
/// * `inner_class_name` (Lot 6b) is `Some(Inner)` for a `std::vector<Inner>`
///   field whose element is a custom struct (`Inner` the ROOT class name of
///   the element type, honouring `#[oxyroot(class_name = "...")]`): the
///   streamer element then carries `fTypeName = "vector<Inner>"`, `fCtype =
///   61` (`kObject`) and the ROOT title `" (Inner)"`. `None` for every
///   primitive / `String` element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructVecElement {
    /// Canonical C++ element type name folded into the checksum as
    /// `vector<{root_type}>` (e.g. `signed char`, `long`, `string`).
    pub root_type: &'static str,
    /// ROOT `TStreamerSTL::fCtype` (`TDataType` code, or 61 `kObject` for
    /// `string`).
    pub ctype: i32,
    /// Element size in bytes (1 for `bool`).
    pub esize: i32,
    /// ROOT class name of the element type when the element is a custom
    /// struct (Lot 6b), `None` for every primitive / `String` element.
    pub inner_class_name: Option<&'static str>,
}

/// Field descriptor of a custom struct written as an unsplit
/// `TBranchElement` branch (ROOT `TStreamerInfo` streamer elements).
///
/// Produced by [`Marshaler::kind`] for `MarshallerKind::Struct` types
/// (typically by `#[derive(Marshaler)]`, or by a manual `impl Marshaler`):
/// one descriptor per struct field, in declaration order. `root_type` is the
/// C++ type name ROOT writes in `TStreamerElement::fTypeName` (e.g. `bool`,
/// `int`, `float`, `double`, `int8_t`, `uint16_t`, `Long64_t`, ...);
/// `array_len` is `Some(N)` for a 1D fixed-size array `[T; N]` field (ROOT
/// `fArrayDim = 1`, `fArrayLength = N`, `fType = kOffsetL + basic`) and
/// `None` for a scalar field.
///
/// A 1D `Vec<T>` field (`T` a primitive or `String`) carries `vec:
/// Some(StructVecElement { .. })` describing the element ROOT type, and is
/// written as a `TStreamerSTL` element (ROOT `fType = 300` / `kSTL`,
/// `fSTLtype = 1` / `kSTLvector`).
///
/// A nested custom struct field (Lot 6a) carries `nested:
/// Some(NestedStructInfo { .. })` with the ROOT class name and field
/// descriptors of the nested type, and is written as a `TStreamerObjectAny`
/// element (ROOT `fType` = `kAny` = 62) whose per-entry payload is framed
/// the ROOT object-wise way (`[masked u32 count][i16 class version]` + the
/// nested struct's bare member sequence, ROOT `WriteClassBuffer`), while the
/// nested type contributes its own `TStreamerInfo` record to the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructField {
    /// Data-member name as recorded in `TStreamerElement::fName`.
    pub name: &'static str,
    /// C++ type name as recorded in `TStreamerElement::fTypeName`.
    pub root_type: &'static str,
    /// `Some(N)` for a `[T; N]` field, `None` for a scalar field.
    pub array_len: Option<usize>,
    /// `Some(..)` for a 1D `Vec<T>` field: the ROOT element type metadata of
    /// the `TStreamerSTL` element. `None` for scalar and `[T; N]` fields.
    pub vec: Option<StructVecElement>,
    /// `Some(..)` for a nested custom struct field (Lot 6a): the ROOT class
    /// name and field descriptors of the nested type, used to emit the
    /// `TStreamerObjectAny` element and the nested type's own
    /// `TStreamerInfo` record. `None` for every other field kind.
    pub nested: Option<NestedStructInfo>,
}

/// Metadata of a nested custom struct field (Lot 6a): the ROOT class name of
/// the nested type and its field descriptors, in declaration order.
///
/// Produced by the `#[derive(Marshaler)]` macro for a plain path-typed field
/// whose type implements `Marshaler` with `MarshallerKind::Struct`, and
/// consumed by `make_struct_streamer_infos` to emit:
///
/// * one `TStreamerObjectAny` element (`fType` = `kAny` = 62, `fTypeName` =
///   the ROOT class name, `fSize` = `std::mem::size_of` of the nested type)
///   in the parent's `TStreamerInfo`, and
/// * one `TStreamerInfo` record per nested level (deduplicated by class
///   name, in first-encounter depth-first order) with `fClassVersion = 1`
///   and the ROOT-faithful `fCheckSum`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NestedStructInfo {
    /// ROOT class name of the nested type (`Marshaler::class_name()`,
    /// honouring `#[oxyroot(class_name = "...")]`).
    pub class_name: &'static str,
    /// Field descriptors of the nested type, in declaration order.
    pub fields: &'static [StructField],
}

#[derive(Debug, PartialEq)]
pub enum MarshallerKind {
    Primitive,
    Array {
        shape: Vec<i32>,
        tys: String,
    },
    Slice {
        std: MarshallerKindStd,
    },
    String,
    /// Flat custom struct (primitive fields and 1D fixed-size arrays of
    /// primitives only) written as an unsplit (`splitlevel = 0`)
    /// `TBranchElement` branch, carrying one field descriptor per struct
    /// field (see [`StructField`]).
    Struct {
        fields: Vec<StructField>,
    },
    /// Default kind for internal or metadata [`Marshaler`] implementations
    /// that do not describe a standalone `TTree` branch column.
    Unsupported,
}

/// Trait that permits writing a type to an ROOT file.
///
/// Examples of types that implement this:
///
/// * Primitive integers, floats, etc
pub trait Marshaler {
    fn marshal(&self, w: &mut WBuffer) -> Result<i64>;

    /// Marshal a single struct field by 0-based declaration index into `w`,
    /// returning the number of bytes written (Lot 7a split writing).
    ///
    /// The `#[derive(Marshaler)]` macro generates an override dispatching on
    /// `index` to the exact same per-field write statements as
    /// [`marshal`](#tymethod.marshal), so concatenating `marshal_field(0..N)`
    /// over every field index of a flat struct is byte-identical to
    /// `marshal`. The default implementation returns `Err` (the type does not
    /// support split field marshaling); manual `Marshaler` implementations
    /// keep working unchanged through this default.
    ///
    /// # Examples
    ///
    /// ```
    /// use oxyroot::{Marshaler, WBuffer};
    ///
    /// #[derive(Marshaler)]
    /// struct Pt {
    ///     x: i32,
    ///     y: f32,
    /// }
    ///
    /// let p = Pt { x: 7, y: 1.5 };
    ///
    /// // Per-field marshaling...
    /// let mut w_split = WBuffer::new(0);
    /// let n0 = p.marshal_field(0, &mut w_split).unwrap();
    /// let n1 = p.marshal_field(1, &mut w_split).unwrap();
    ///
    /// // ...is byte-identical to whole-struct marshaling.
    /// let mut w_whole = WBuffer::new(0);
    /// p.marshal(&mut w_whole).unwrap();
    /// let whole = w_whole.buffer();
    /// assert_eq!(w_split.buffer(), whole);
    /// assert_eq!((n0 + n1) as usize, whole.len());
    ///
    /// // Out-of-bounds indices return Err.
    /// assert!(p.marshal_field(2, &mut WBuffer::new(0)).is_err());
    /// ```
    fn marshal_field(&self, _index: usize, _w: &mut WBuffer) -> Result<i64>
    where
        Self: Sized,
    {
        Err(Error::Format(format!(
            "type '{}' does not support split field marshaling",
            Self::class_name()
        )))
    }

    /// Marshal a field addressed by a non-empty 0-based declaration index
    /// path into `w` (Lot 7c-1 recursive split writing).
    ///
    /// A single-element path `&[i]` delegates to [`Self::marshal_field`],
    /// so it marshals the field declared at index `i` of this type with the
    /// exact same bytes (including the ROOT `kAny` class-buffer framing of a
    /// nested custom struct field, written by `#[derive(Marshaler)]` through
    /// [`WBuffer::write_struct_nested_member`]).
    ///
    /// For a deeper path `&[i, rest @ ..]`, the `#[derive(Marshaler)]` macro
    /// dispatches recursively into the nested struct field at index `i`: it
    /// calls `Marshaler::marshal_field_path(&self.field_i, rest, w)`, so the
    /// path addresses a leaf field at arbitrary nesting depth. The single
    /// element arm is matched FIRST, which guarantees `rest` is non-empty for
    /// every deeper arm and lets a 1-element path `&[i]` marshal an unsplit
    /// `Inner` leaf (e.g. at `split_level = 1`) through `marshal_field`.
    ///
    /// The default implementation only supports the single-element path
    /// (delegating to [`Self::marshal_field`]); a deeper path returns `Err`
    /// because a manual `Marshaler` implementation carries no nested struct
    /// descriptors. Manual implementations therefore keep working unchanged
    /// through this default.
    ///
    /// # Examples
    ///
    /// ```
    /// use oxyroot::{Marshaler, WBuffer};
    ///
    /// #[derive(Marshaler)]
    /// struct Inner {
    ///     x: i32,
    /// }
    ///
    /// #[derive(Marshaler)]
    /// struct Outer {
    ///     id: i32,
    ///     inner: Inner,
    /// }
    ///
    /// let o = Outer { id: 7, inner: Inner { x: 9 } };
    ///
    /// // A 1-element path marshals the field exactly like `marshal_field`.
    /// let mut w_path = WBuffer::new(0);
    /// let n = o.marshal_field_path(&[1], &mut w_path).unwrap();
    /// let mut w_field = WBuffer::new(0);
    /// let n2 = o.marshal_field(1, &mut w_field).unwrap();
    /// assert_eq!(n, n2);
    /// assert_eq!(w_path.buffer(), w_field.buffer());
    ///
    /// // A deeper path descends into the nested struct field.
    /// let mut w_deep = WBuffer::new(0);
    /// let n3 = o.marshal_field_path(&[1, 0], &mut w_deep).unwrap();
    /// let mut w_inner = WBuffer::new(0);
    /// let n4 = Inner { x: 9 }.marshal_field(0, &mut w_inner).unwrap();
    /// assert_eq!(n3, n4);
    /// assert_eq!(w_deep.buffer(), w_inner.buffer());
    ///
    /// // An empty path returns Err.
    /// assert!(o.marshal_field_path(&[], &mut WBuffer::new(0)).is_err());
    /// ```
    fn marshal_field_path(&self, path: &[usize], w: &mut WBuffer) -> Result<i64>
    where
        Self: Sized,
    {
        match path {
            [index] => self.marshal_field(*index, w),
            _ => Err(Error::Format(format!(
                "type '{}' does not support nested split field path {:?}",
                Self::class_name(),
                path
            ))),
        }
    }

    /// Marshal the `kSTLNode` element-count entry of a split `Vec<Inner>`
    /// field addressed by `path` into `w` (Lot 7c-2 split `Vec<Inner>`
    /// writing).
    ///
    /// A `kSTLNode` (`TBranchElement` `fType = 4`, `fStreamerType = 300`
    /// `kSTL`) is the split parent of a `std::vector<Inner>` column: its
    /// basket payload is ONE bare 4-byte big-endian `i32` holding the
    /// element count of the entry (no `00 0A` version field, no byte-count
    /// header — see [`WBuffer::write_stl_vec_len`]). The element values
    /// themselves are written column-wise by
    /// [`marshal_vec_element_field`](#tymethod.marshal_vec_element_field).
    ///
    /// A single-element path `&[i]` addresses the `Vec<Inner>` field declared
    /// at index `i` of this type. For a deeper path `&[i, rest @ ..]`, the
    /// `#[derive(Marshaler)]` macro dispatches recursively into the nested
    /// struct field at index `i` (the same convention as
    /// [`marshal_field_path`](#tymethod.marshal_field_path)), so a `Vec<Inner>`
    /// reached through nested custom structs is addressable at any depth.
    ///
    /// Returns `(element_count, bytes_written)`. The split writer updates the
    /// column's ROOT `fMaximum` from the returned count
    /// (`max_len = max(max_len, count)`), so the count is never derived from a
    /// second source of truth.
    ///
    /// The default implementation returns `Err` (the type does not support
    /// split `Vec<Inner>` marshaling); manual `Marshaler` implementations keep
    /// working unchanged through this default.
    fn marshal_vec_len(&self, path: &[usize], _w: &mut WBuffer) -> Result<(usize, i64)>
    where
        Self: Sized,
    {
        Err(Error::Format(format!(
            "type '{}' does not support split Vec<Inner> length path {:?}",
            Self::class_name(),
            path
        )))
    }

    /// Marshal ONE columnar `kSTLMemberNode` field (`elem_idx` inside each
    /// element of the `Vec<Inner>` addressed by `vec_path`) into `w`
    /// (Lot 7c-2 split `Vec<Inner>` writing).
    ///
    /// A `kSTLMemberNode` (`TBranchElement` `fType = 41`) is one column of
    /// the split `std::vector<Inner>` hierarchy: its basket payload holds the
    /// values of a single element field across the WHOLE entry's vector. The
    /// framing depends on the element field kind:
    ///
    /// * a primitive scalar or a `[T; N]` of primitives writes ZERO bytes when
    ///   the vector is empty, otherwise the `n` concatenated
    ///   [`marshal_field`](#tymethod.marshal_field) payloads with NO header;
    /// * a `String` field ALWAYS writes the `TStreamerSTLstring` header plus
    ///   the `n` bare `TString`s, even when the vector is empty (see
    ///   [`WBuffer::write_stl_member_strings`]).
    ///
    /// `vec_path` addresses the `Vec<Inner>` field (with the same recursion
    /// rules as [`marshal_vec_len`](#tymethod.marshal_vec_len)); `elem_idx`
    /// is the 0-based index of the element field INSIDE `Inner` whose column
    /// is being written.
    ///
    /// Returns the total number of bytes written for this entry. The default
    /// implementation returns `Err`; manual `Marshaler` implementations keep
    /// working unchanged through this default.
    fn marshal_vec_element_field(
        &self,
        vec_path: &[usize],
        elem_idx: usize,
        _w: &mut WBuffer,
    ) -> Result<i64>
    where
        Self: Sized,
    {
        Err(Error::Format(format!(
            "type '{}' does not support split Vec<Inner> element path {:?}[{}]",
            Self::class_name(),
            vec_path,
            elem_idx
        )))
    }

    /// Marshal `field_idx` for a slice of `Self` as a `kSTLMemberNode` column
    /// entry into `w` (Lot 7c-2 split `Vec<Inner>` writing).
    ///
    /// Unlike [`marshal_vec_len`](#tymethod.marshal_vec_len) and
    /// [`marshal_vec_element_field`](#tymethod.marshal_vec_element_field),
    /// which are methods on the OUTER struct owning the `Vec<Inner>` field,
    /// this is an associated function on the ELEMENT type `Inner` itself:
    /// `slice` is the whole entry's vector of elements and `field_idx` is the
    /// 0-based declaration index of the element field whose column is written.
    ///
    /// The `#[derive(Marshaler)]` macro generates an override for every
    /// derivable element field kind (primitive scalar, `[T; N]` of primitives
    /// and `String`); the default returns `Err` so manual `Marshaler`
    /// implementations keep working unchanged.
    fn marshal_slice_field(slice: &[Self], field_idx: usize, _w: &mut WBuffer) -> Result<i64>
    where
        Self: Sized,
    {
        let _ = slice;
        Err(Error::Format(format!(
            "type '{}' does not support split Vec<Inner> slice field {}",
            Self::class_name(),
            field_idx
        )))
    }

    fn kind() -> MarshallerKind
    where
        Self: Sized,
    {
        MarshallerKind::Unsupported
    }

    fn root_code() -> String
    where
        Self: Sized,
    {
        String::new()
    }

    fn class_name() -> String
    where
        Self: Sized,
    {
        type_name::<Self>().to_string()
    }
}

/// Used by WBranch to marshal objects into a ROOT buffer.
impl Marshaler for Box<dyn Marshaler> {
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        self.as_ref().marshal(w)
    }
}

/// Automatically implemented if [Unmarshaler] is implemented
pub trait UnmarshalerInto {
    type Item: Default + Unmarshaler;
    fn unmarshal_into(r: &mut RBuffer) -> Result<Self::Item>;
    fn classe_name() -> Option<Vec<String>>;

    /// Forwards [`Unmarshaler::fixed_wire_size`] of [`Self::Item`].
    ///
    /// Mirrored on this trait because [`Branch::as_iter`](crate::Branch::as_iter)
    /// and [`Branch::as_iter_unchecked`](crate::Branch::as_iter_unchecked) are
    /// bounded by `T: UnmarshalerInto<Item = T>` only: inside such a generic,
    /// [`Self::Item`]'s own [`Unmarshaler`] associated items are not directly
    /// callable, so the fast-path dispatch reads the wire size through this
    /// forwarding item. The blanket implementation below forwards
    /// [`Unmarshaler::fixed_wire_size`]; manual implementations keep the
    /// `None` default (no fixed-size fast path).
    #[inline]
    fn fixed_wire_size() -> Option<usize> {
        None
    }

    /// Forwards [`Unmarshaler::decode_fixed`] of [`Self::Item`].
    ///
    /// Same forwarding rationale as [`Self::fixed_wire_size`]: returns `None`
    /// by default (no fixed-size fast path); the blanket implementation
    /// delegates to [`Unmarshaler::decode_fixed`] on [`Self::Item`].
    #[inline]
    fn decode_fixed(_bytes: &[u8]) -> Option<Self::Item> {
        None
    }
}

impl<T> UnmarshalerInto for T
where
    T: Default + Unmarshaler,
{
    type Item = T;

    fn unmarshal_into(r: &mut RBuffer) -> Result<Self::Item> {
        let mut a: Self::Item = Self::Item::default();
        Unmarshaler::unmarshal(&mut a, r)?;
        Ok(a)
    }

    fn classe_name() -> Option<Vec<String>> {
        T::class_name()
    }

    #[inline]
    fn fixed_wire_size() -> Option<usize> {
        T::fixed_wire_size()
    }

    #[inline]
    fn decode_fixed(bytes: &[u8]) -> Option<Self::Item> {
        T::decode_fixed(bytes)
    }
}

pub(crate) fn ensure_maximum_supported_version(
    read_version: i16,
    max_supported_version: i16,
    class_involved: &str,
) -> Result<()> {
    if read_version > max_supported_version {
        return Err(Error::VersionTooHigh(Box::new(VersionTooHighError {
            class: class_involved.into(),
            version_read: read_version,
            max_expected: max_supported_version,
        })));
    }
    Ok(())
}

pub(crate) fn ensure_minimum_supported_version(
    read_version: i16,
    min_supported_version: i16,
    class_involved: &str,
) -> Result<()> {
    if read_version <= min_supported_version {
        return Err(Error::VersionTooLow(Box::new(VersionTooLowError {
            class: class_involved.into(),
            version_read: read_version,
            min_expected: min_supported_version,
        })));
    }
    Ok(())
}
