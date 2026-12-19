pub use error::Error;
pub use error::Result;
use rbuffer::RBuffer;
use std::any::{TypeId, type_name};
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::hash::Hash;

pub mod consts;
mod error;
pub mod rbuffer;
pub mod wbuffer;

pub(crate) use crate::rbytes::wbuffer::WBuffer;
use paste::paste;

/// Header represents a type header in a ROOT buffer.
///
#[derive(Default, Debug)]
pub(crate) struct Header {
    /// name of the type being guarded by this header.
    _name: String,
    /// version of the type being guarded by this header.
    pub(crate) vers: i16,
    /// position of the type in the ROOT buffer.
    pos: i64,
    /// length of the value in the ROOT buffer.
    len: u32,
}

impl Header {
    /// Return whether unread bytes remain within this header's byte-count
    /// span (or `true` when no byte count was written).
    pub(crate) fn has_more_bytes(&self, current_pos: i64) -> bool {
        self.len == 0 || current_pos < self.pos + 4 + self.len as i64
    }
}

/// RVersioner is the interface implemented by an object that
/// can tell the ROOT system what is its current version.
pub(crate) trait RVersioner {
    fn rversion(&self) -> i16;
}

/// StreamerInfoContext defines the protocol to retrieve a ROOT STREAMER_INFO
/// metadata type by name.
pub trait StreamerInfoContext {}

/// Trait that permits reading a type from an ROOT file.
///
/// Examples of types that implement this:
///
/// * Primitive integers, floats, etc
/// * Owned byte containers (`Vec<T>`, `HashMap<K,V>`, `HashSet<K>`)
pub trait Unmarshaler {
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()>;

    /// Returns the kind of the type as C++ typename. Used to check if the type is supported.
    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        None
    }
}
#[derive(Debug)]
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

#[derive(Debug)]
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
        Err(Error::Misc(format!(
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
            _ => Err(Error::Misc(format!(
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
        Err(Error::Misc(format!(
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
        Err(Error::Misc(format!(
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
        Err(Error::Misc(format!(
            "type '{}' does not support split Vec<Inner> slice field {}",
            Self::class_name(),
            field_idx
        )))
    }

    fn kind() -> MarshallerKind
    where
        Self: Sized,
    {
        unimplemented!("Marshaler.rust_type_to_kind for {}", type_name::<Self>())
    }

    fn root_code() -> String
    where
        Self: Sized,
    {
        unimplemented!("Marshaler.root_code for {}", type_name::<Self>())
    }

    fn class_name() -> String
    where
        Self: Sized,
    {
        unimplemented!("Marshaler.class_name for {}", type_name::<Self>())
    }
}

/// Used by WBranch to marshal objects into a ROOT buffer.
impl Marshaler for Box<dyn Marshaler> {
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        self.as_ref().marshal(w)
    }
}

macro_rules! impl_marshalers_primitive {
    ($ftype:ty, $buffer_read_fn:ident, $buffer_write_fn:ident) => {
        impl Unmarshaler for $ftype {
            fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
                *self = r.$buffer_read_fn()?;
                Ok(())
            }

            fn class_name() -> Option<Vec<String>>
            where
                Self: Sized,
            {
                let tys = type_name::<Self>();
                let ret = match tys {
                    "i32" => "int32_t",
                    "u32" => "uint32_t",
                    "i64" => "int64_t",
                    "u64" => "uint64_t",
                    "i16" => "int16_t",
                    "u16" => "uint16_t",
                    "i8" => "int8_t",
                    "u8" => "uint8_t",
                    "f32" => "float",
                    "f64" => "double",
                    "bool" => "bool",
                    _ => unimplemented!("Unmarshaler.class_name for {}", type_name::<Self>()),
                };
                Some(vec![ret.to_string()])
            }
        }

        impl Marshaler for $ftype {
            fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
                let beg = w.pos();
                w.$buffer_write_fn(*self)?;
                Ok(w.pos() - beg)
            }

            fn kind() -> MarshallerKind
            where
                Self: Sized,
            {
                MarshallerKind::Primitive
            }

            fn class_name() -> String
            where
                Self: Sized,
            {
                let tys = type_name::<Self>();
                let ret = match tys {
                    "i32" => "int32_t",
                    "u32" => "uint32_t",
                    "i64" => "int64_t",
                    "u64" => "uint64_t",
                    "i16" => "int16_t",
                    "u16" => "uint16_t",
                    "i8" => "int8_t",
                    "u8" => "uint8_t",
                    "f32" => "float",
                    "f64" => "double",
                    "bool" => "bool",

                    _ => unimplemented!("Marshaler.class_name for {}", type_name::<Self>()),
                };
                ret.to_string()
            }

            fn root_code() -> String {
                // TODO: use a macro to generate this
                let ty = TypeId::of::<Self>();
                if ty == TypeId::of::<i8>() {
                    return "B".to_string();
                }

                if ty == TypeId::of::<u8>() {
                    return "b".to_string();
                }

                if ty == TypeId::of::<i16>() {
                    return "S".to_string();
                }

                if ty == TypeId::of::<u16>() {
                    return "s".to_string();
                }

                if ty == TypeId::of::<i32>() {
                    return "I".to_string();
                }

                if ty == TypeId::of::<u32>() {
                    return "i".to_string();
                }

                if ty == TypeId::of::<i64>() {
                    return "L".to_string();
                }

                if ty == TypeId::of::<u64>() {
                    return "l".to_string();
                }

                if ty == TypeId::of::<f32>() {
                    return "F".to_string();
                }

                if ty == TypeId::of::<f64>() {
                    return "D".to_string();
                }

                if ty == TypeId::of::<bool>() {
                    // ROOT 6.32.24 maps the leaftype tag 'O' to a `TLeafO`
                    // leaf read back as `Bool_t` (TBranch.cxx:366); "B" would
                    // instead yield a signed `TLeafB` (`Char_t`).
                    return "O".to_string();
                }

                unimplemented!("Marshaler.root_code for {}", type_name::<Self>())
            }
        }
    };

    ($ftype:ty) => {
        paste! {
            impl_marshalers_primitive!($ftype, [<read_$ftype>], [<write_$ftype>]);
        }

        paste! {
                    impl $crate::root::traits::Object for $ftype {
                fn class(&self) -> &'_ str {
                "[<$ftype>]"
                }
            }
        }
    };
}

impl_marshalers_primitive!(i8);

impl_marshalers_primitive!(u8);
impl_marshalers_primitive!(i16);
impl_marshalers_primitive!(u16);
impl_marshalers_primitive!(i32);
impl_marshalers_primitive!(u32);
impl_marshalers_primitive!(i64);
impl_marshalers_primitive!(u64);

impl_marshalers_primitive!(f32);
impl_marshalers_primitive!(f64);
impl_marshalers_primitive!(bool);

impl Unmarshaler for String {
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
        r.do_skip_header()?;
        *self = r.read_string()?.to_string();
        Ok(())
    }

    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        Some(["string", "char*", "TString"].map(String::from).to_vec())
    }
}

impl Marshaler for String {
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        let beg = w.pos();
        w.write_string(self)?;
        Ok(w.pos() - beg)
    }

    fn kind() -> MarshallerKind {
        MarshallerKind::String
    }

    fn root_code() -> String {
        "string".to_string()
    }

    fn class_name() -> String
    where
        Self: Sized,
    {
        "string".to_string()
    }
}

impl<T> Unmarshaler for Vec<T>
where
    T: UnmarshalerInto<Item = T>,
{
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
        r.do_skip_header()?;
        let size = r.read_i32()?;

        self.reserve(size as usize);
        r.set_skip_header(None);

        for _ in 0..size {
            let a = r.read_object_into::<T>()?;
            self.push(a);
        }

        Ok(())
    }

    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        match T::classe_name() {
            None => None,
            Some(tys) => tys
                .iter()
                .map(|t| format!("vector<{}>", t))
                .collect::<Vec<String>>()
                .into(),
        }
    }
}

impl<T> Marshaler for Vec<T>
where
    T: Marshaler,
{
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        let beg = w.pos();
        w.write_i32(self.len() as i32)?;
        for item in self.iter() {
            item.marshal(w)?;
        }
        Ok(w.pos() - beg)
    }

    fn kind() -> MarshallerKind {
        MarshallerKind::Slice {
            std: MarshallerKindStd::Vector {
                class_name: T::class_name(),
            },
        }
    }

    fn root_code() -> String {
        format!("vector<{}>", T::root_code())
    }

    fn class_name() -> String
    where
        Self: Sized,
    {
        format!("vector<{}>", T::class_name())
    }
}

impl<T> Unmarshaler for HashSet<T>
where
    T: UnmarshalerInto<Item = T> + Eq + Hash,
{
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
        r.do_skip_header()?;
        let size = r.read_i32()?;
        self.reserve(size as usize);
        r.set_skip_header(None);
        for _ in 0..size {
            let a = r.read_object_into::<T>()?;
            self.insert(a);
        }
        Ok(())
    }

    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        match T::classe_name() {
            None => None,
            Some(tys) => vec![format!("set<{}>", tys.first().unwrap())].into(),
        }
    }
}

impl<K, V> Unmarshaler for HashMap<K, V>
where
    V: UnmarshalerInto<Item = V>,
    K: UnmarshalerInto<Item = K> + Eq + Hash,
{
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
        r.do_skip_header()?;

        let size = r.read_i32()?;
        let mut keys = Vec::with_capacity(size as usize);
        let mut values = Vec::with_capacity(size as usize);

        r.set_skip_header(Some(6));

        for _i in 0..size {
            // r.set_skip_header(Some(0));
            let k = r.read_object_into::<K>()?;
            r.set_skip_header(Some(0));
            keys.push(k);
        }

        r.set_skip_header(Some(6));
        for _i in 0..size {
            let v = r.read_object_into::<V>()?;
            r.set_skip_header(Some(0));
            values.push(v);
        }

        self.reserve(size as usize);

        keys.into_iter().zip(values).for_each(|(k, v)| {
            self.insert(k, v);
        });

        Ok(())
    }
}

impl<T, const N: usize> Unmarshaler for [T; N]
where
    T: UnmarshalerInto<Item = T>,
{
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
        // for i in 0..N {
        //     self[i].unmarshal(r).unwrap();
        // }

        for item in self.iter_mut().take(N) {
            *item = r.read_object_into::<T>()?;
        }
        Ok(())
    }

    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        match T::classe_name() {
            None => None,
            Some(tys) => tys
                .iter()
                .map(|t| format!("{}[{N}]", t))
                .collect::<Vec<String>>()
                .into(),
        }
    }
}

impl<T, const N: usize> Marshaler for [T; N]
where
    T: Marshaler,
{
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        let beg = w.pos();
        for item in self.iter().take(N) {
            item.marshal(w)?;
        }
        Ok(w.pos() - beg)
    }

    fn kind() -> MarshallerKind {
        MarshallerKind::Array {
            shape: vec![N as i32],
            tys: type_name::<T>().to_string(),
        }
    }

    fn root_code() -> String {
        format!("[{}]/{}", N, T::root_code())
    }
}

/// Automatically implemented if [Unmarshaler] is implemented
pub trait UnmarshalerInto {
    type Item: Default + Unmarshaler;
    fn unmarshal_into(r: &mut RBuffer) -> Result<Self::Item>;
    fn classe_name() -> Option<Vec<String>>;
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
}

pub fn ensure_maximum_supported_version(
    read_version: i16,
    max_supported_version: i16,
    class_involved: &str,
) -> Result<()> {
    if read_version > max_supported_version {
        return Err(Error::VersionTooHigh {
            class: class_involved.into(),
            version_read: read_version,
            max_expected: max_supported_version,
        });
    }
    Ok(())
}

pub fn ensure_minimum_supported_version(
    read_version: i16,
    min_supported_version: i16,
    class_involved: &str,
) -> Result<()> {
    if read_version <= min_supported_version {
        return Err(Error::VersionTooLow {
            class: class_involved.into(),
            version_read: read_version,
            min_expected: min_supported_version,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::rbytes::Marshaler;

    /// ROOT 6.32.24 maps the branch leaftype tag `'O'` to a `TLeafO` leaf
    /// (`tree/tree/src/TBranch.cxx:366`), so `bool` (`Bool_t`) must use the
    /// `"O"` root code, not `"B"` (signed `Char_t` -> `TLeafB`).
    #[test]
    fn bool_root_code_is_o() {
        assert_eq!(<bool as Marshaler>::root_code(), "O");
    }

    /// `[T; N]` root codes are formatted `"[N]/{T}"`, so `[bool; N]` must
    /// carry the bool `"O"` tag as well.
    #[test]
    fn bool_array_root_code_uses_o() {
        assert_eq!(<[bool; 3] as Marshaler>::root_code(), "[3]/O");
    }
}
