use num;
use num_derive::FromPrimitive;
use num_derive::ToPrimitive;
use std::cmp::Ordering;

#[derive(Debug)]
pub enum CantMakeError {
    EnumNamedFromInteger(i32),
    /// `EnumNamed::from_string` received an unknown or malformed type string.
    EnumNamedFromString(String),
    IntegerFromEnumNamed(EnumNamed),
    ESTLTypeFromInteger(i32),
    EReadWriteFromInteger(i32),
}

pub type Result<T> = std::result::Result<T, CantMakeError>;

#[derive(Debug, Clone, PartialEq)]
pub enum Enum {
    Named(EnumNamed),
    Int(i32),
}

impl Default for Enum {
    fn default() -> Self {
        Self::Named(EnumNamed::default())
    }
}

impl From<EnumNamed> for Enum {
    fn from(e: EnumNamed) -> Self {
        Self::Named(e)
    }
}

impl Enum {
    pub fn from_i32(i: i32) -> Self {
        match EnumNamed::from_i32(i) {
            Ok(ii) => Self::Named(ii),
            Err(_) => Enum::Int(i),
        }
    }

    pub fn to_i32(&self) -> i32 {
        // match  { }

        match self {
            Self::Named(o) => *o as i32,
            Enum::Int(i) => *i,
        }
    }
}

#[derive(FromPrimitive, ToPrimitive, Default, Debug, Copy, Clone, PartialEq)]
pub enum EnumNamed {
    #[default]
    Base = 0,
    // Base class
    Char = 1,
    Short = 2,
    Int = 3,
    Long = 4,
    Float = 5,
    Counter = 6,
    // Counter for array size
    CharStar = 7,
    // Pointer to array of char
    Double = 8,
    Double32 = 9,
    LegacyChar = 10,
    // Equal to TDataType's kchar
    UChar = 11,
    UShort = 12,
    UInt = 13,
    ULong = 14,
    Bits = 15,
    Long64 = 16,
    ULong64 = 17,
    Bool = 18,
    Float16 = 19,
    OffsetL = 20,
    /// Fixed size array
    OffsetP = 40,
    // OffsetP_3 = 43,
    OffsetP16 = 56,
    /// Pointer to object
    Object = 61,
    // Class  derived from TObject, or for TStreamerSTL::fCtype non-pointer elements
    Any = 62,
    // Class  not derived from TObject
    Objectp = 63,
    // Class* derived from TObject and with    comment field //->Class, or for TStreamerSTL::fCtype: pointer elements
    ObjectP = 64,
    // Class* derived from TObject and with NO comment field //->Class
    TString = 65,
    // TString, special case
    TObject = 66,
    // TObject, special case
    TNamed = 67,
    // TNamed,  special case
    Anyp = 68,
    // Class* not derived from TObject with    comment field //->Class
    AnyP = 69,
    // Class* not derived from TObject with NO comment field //->Class
    AnyPnoVT = 70,
    // Class* not derived from TObject with NO comment field //->Class and Class has NO virtual table
    STLp = 71, // Pointer to STL container

    Skip = 100,
    SkipL = 120,
    SkipP = 140,

    Conv = 200,
    ConvL = 220,
    ConvP = 240,

    Stl = 300,
    STLstring = 365,

    Streamer = 500,
    StreamLoop = 501,
    /// Cache the value in memory than is not part of the object but is accessible via a SchemaRule
    Cache = 600,
    Artificial = 1000,
    CacheNew = 1001,
    CacheDelete = 1002,

    NeedObjectForVirtualBaseClass = 99997,
    Missing = 99999,
}

impl EnumNamed {
    pub fn from_i32(i: i32) -> Result<Self> {
        num::FromPrimitive::from_i32(i).ok_or(CantMakeError::EnumNamedFromInteger(i))
    }

    pub fn to_i32(self) -> Result<i32> {
        num::ToPrimitive::to_i32(&self).ok_or(CantMakeError::IntegerFromEnumNamed(self))
    }

    pub fn from_string(s: &str) -> Result<Self> {
        match s {
            "int" => Ok(EnumNamed::Int),
            "Int_t" => Ok(EnumNamed::Int),
            "int32_t" => Ok(EnumNamed::Int),
            "uint32_t" => Ok(EnumNamed::UInt),
            "int8_t" => Ok(EnumNamed::Char),
            "uint8_t" => Ok(EnumNamed::UChar),
            "unsigned int" => Ok(EnumNamed::UInt),
            "UInt_t" => Ok(EnumNamed::UInt),
            "short" => Ok(EnumNamed::Short),
            "Short_t" => Ok(EnumNamed::Short),
            "int16_t" => Ok(EnumNamed::Short),
            "unsigned short" => Ok(EnumNamed::UShort),
            "UShort_t" => Ok(EnumNamed::UShort),
            "uint16_t" => Ok(EnumNamed::UShort),
            "int64_t" => Ok(EnumNamed::Long64),
            "uint64_t" => Ok(EnumNamed::ULong64),
            "float" => Ok(EnumNamed::Float),
            "double" => Ok(EnumNamed::Double),
            "bool" => Ok(EnumNamed::Bool),
            // `std::string` elements of an STL container are streamed by
            // TStreamerSTL with fCtype = kObject (61): ROOT 6.32.24's
            // TStreamerSTL proxy constructor (core/meta/src/TStreamerElement.cxx,
            // `fCtype = TVirtualStreamerInfo::kObject` when the collection
            // proxy has a value class) writes 61 for `vector<string>` members,
            // as observed in the streamer info of ROOT-written files (e.g.
            // tests/stl_containers/stl_containers.root: fSTLtype = 1,
            // fCtype = 61). The kSTLstring (365) ctype belongs to the separate
            // TStreamerSTLstring streamer used for bare `std::string` members.
            "string" => Ok(EnumNamed::Object),
            // Element class names of a nested STL vector (`vector<vector<T>>`
            // and deeper) are themselves `vector<...>` templates. ROOT 6.32.24
            // streams such members with a single TStreamerSTL whose fCtype is
            // kObject (61): the TStreamerSTL proxy constructor
            // (core/meta/src/TStreamerElement.cxx) sets
            // `fCtype = TVirtualStreamerInfo::kObject` whenever the collection
            // proxy has a (non-pointer) value class, and the value class of
            // `vector<vector<T>>` is the class `vector<T>`; the string
            // constructor reaches the same result because
            // `TClass::GetClass("vector<T>")` resolves to the emulated
            // collection class. Observed in ROOT-written files
            // (tests/stl_containers/stl_containers.root): the
            // `vector<vector<int> >` StreamerInfo carries one TStreamerSTL
            // element with fSTLtype = 1 (kSTLvector) and fCtype = 61
            // (kObject). The strict guard requires both the `vector<` prefix
            // and the closing `>` so that every nesting level is accepted
            // while malformed names (e.g. "vector<int") still fall through to
            // the `Err(CantMakeError::EnumNamedFromString(_))` arm below.
            s if s.starts_with("vector<") && s.ends_with('>') => Ok(EnumNamed::Object),
            _ => Err(CantMakeError::EnumNamedFromString(s.to_string())),
        }
    }
}

#[derive(FromPrimitive, ToPrimitive, Default, Debug, Clone)]
pub enum ESTLType {
    #[default]
    NotSTL = 0,
    STLvector = 1,
    STLlist = 2,
    STLdeque = 3,
    STLmap = 4,
    STLmultimap = 5,
    STLset = 6,
    STLmultiset = 7,
    STLbitset = 8,
    // Here the c++11 containers start. Order counts. For example,
    // tstreamerelements in written rootfiles carry a value and we cannot
    // introduce shifts.
    STLforwardlist = 9,
    STLunorderedset = 10,
    STLunorderedmultiset = 11,
    STLunorderedmap = 12,
    STLunorderedmultimap = 13,
    STLend = 14,
    STLany = 300,
    /* TVirtualStreamerInfo::kSTL */
    STLstdstring = 365,
    /* TVirtualStreamerInfo::kSTLstring */
}

impl ESTLType {
    pub fn from_i32(i: i32) -> Result<Self> {
        num::FromPrimitive::from_i32(i).ok_or(CantMakeError::ESTLTypeFromInteger(i))
    }

    // pub fn to_i32(&self) -> Result<i32> {
    //     num::ToPrimitive::to_i32(self).ok_or_else(|| anyhow!("Cant make a i32 from {:?}", self))
    // }
}

#[derive(FromPrimitive, ToPrimitive, Default, Debug, Copy, Clone)]
pub enum EReadWrite {
    #[default]
    Base = 0,
    OffsetL = 20,
    OffsetP = 40,
    Counter = 6,
    CharStar = 7,
    Char = 1,
    Short = 2,
    Int = 3,
    Long = 4,
    Float = 5,
    Double = 8,
    Double32 = 9,
    UChar = 11,
    UShort = 12,
    UInt = 13,
    ULong = 14,
    Bits = 15,
    Long64 = 16,
    ULong64 = 17,
    Bool = 18,
    Float16 = 19,
    Object = 61,
    Any = 62,
    Objectp = 63,
    ObjectP = 64,
    TString = 65,
    TObject = 66,
    TNamed = 67,
    Anyp = 68,
    AnyP = 69,
    AnyPnoVT = 70,
    STLp = 71,
    Skip = 100,
    SkipL = 120,
    SkipP = 140,
    Conv = 200,
    ConvL = 220,
    ConvP = 240,
    Stl = 300,
    //ROOT::kSTLany /* 300 */,
    STLstring = 365,
    //ROOT::kSTLstring /* 365 */,
    Streamer = 500,
    StreamLoop = 501,
    Cache = 600,
    // Cache the value in memory than is not part of the object but is accessible via a SchemaRule
    Artificial = 1000,
    CacheNew = 1001,
    CacheDelete = 1002,
    NeedObjectForVirtualBaseClass = 99997,
    Missing = 99999,
}

impl EReadWrite {
    pub fn from_i32(i: i32) -> Result<Self> {
        num::FromPrimitive::from_i32(i).ok_or(CantMakeError::EReadWriteFromInteger(i))
    }

    pub fn to_i32(self) -> i32 {
        // Every `EReadWrite` discriminant fits in `i32` (min 0, max 99999),
        // so the cast is lossless and panic-free.
        self as i32
    }
}

impl From<EReadWrite> for i32 {
    fn from(e: EReadWrite) -> Self {
        e.to_i32()
    }
}

impl PartialEq<EReadWrite> for i32 {
    fn eq(&self, other: &EReadWrite) -> bool {
        *self == other.to_i32()
    }
}

impl PartialOrd<EReadWrite> for i32 {
    fn partial_cmp(&self, other: &EReadWrite) -> Option<Ordering> {
        Some(self.cmp(&other.to_i32()))
    }
}

impl PartialEq<i32> for EReadWrite {
    fn eq(&self, other: &i32) -> bool {
        self.to_i32() == *other
    }
}

impl PartialOrd<i32> for EReadWrite {
    fn partial_cmp(&self, other: &i32) -> Option<Ordering> {
        Some(self.to_i32().cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use crate::rmeta::{CantMakeError, EReadWrite, EnumNamed};

    #[test]
    fn compare_eread_write() {
        let offset_p_p1 = EReadWrite::OffsetP.to_i32();
        assert_eq!(offset_p_p1, EReadWrite::OffsetP);
        let offset_p_p1 = offset_p_p1 + 1;
        assert!(offset_p_p1 > EReadWrite::OffsetP);
        assert!(EReadWrite::OffsetP < offset_p_p1);
    }

    /// `EReadWrite::to_i32` must return the discriminant of every variant
    /// (including the extremes 0 and 99999) without panicking.
    #[test]
    fn to_i32_returns_discriminants() {
        assert_eq!(EReadWrite::Base.to_i32(), 0);
        assert_eq!(EReadWrite::Missing.to_i32(), 99999);
        assert_eq!(EReadWrite::NeedObjectForVirtualBaseClass.to_i32(), 99997);
        assert_eq!(EReadWrite::Object.to_i32(), 61);
        assert_eq!(i32::from(EReadWrite::Stl), 300);
    }

    /// `EnumNamed::from_string` must map the element class names produced by
    /// the `Marshaler::class_name()` implementations of the write-matrix
    /// element types without panicking:
    ///
    /// * `"bool"` (from `bool::class_name()`) maps to `EnumNamed::Bool` (18),
    ///   the ROOT `TDataType::kBool` ctype used for `vector<bool>` streamer
    ///   elements (ROOT 6.32.24 `TStreamerSTL` proxy constructor,
    ///   `core/meta/src/TStreamerElement.cxx`: `fCtype = proxy.GetType()`
    ///   for basic types).
    /// * `"string"` (from `String::class_name()`) maps to `EnumNamed::Object`
    ///   (61), the ROOT `TStreamerSTL` ctype ROOT 6.32.24 actually writes for
    ///   `vector<string>` members (observed in the streamer info of
    ///   ROOT-written files, e.g. `tests/stl_containers/stl_containers.root`:
    ///   `fSTLtype = 1`, `fCtype = 61`).
    #[test]
    fn from_string_maps_bool_and_string_element_names() {
        assert_eq!(
            EnumNamed::from_string("bool").unwrap(),
            EnumNamed::Bool,
            "\"bool\" must map to EnumNamed::Bool (18)"
        );
        assert_eq!(
            EnumNamed::from_string("string").unwrap(),
            EnumNamed::Object,
            "\"string\" must map to EnumNamed::Object (61), the fCtype ROOT \
             6.32.24 writes for vector<string> TStreamerSTL elements"
        );
        // sanity: the mapped values match the ROOT ctype integers
        assert_eq!(EnumNamed::Bool.to_i32().unwrap(), 18);
        assert_eq!(EnumNamed::Object.to_i32().unwrap(), 61);
    }

    #[test]
    fn from_string_unknown_or_malformed_returns_error() {
        // unknown or malformed type strings must return
        // Err(CantMakeError::EnumNamedFromString(_)) instead of panicking.
        for name in [
            "vector<int",
            "vector<vector<int32_t",
            "",
            "UnknownCustomType",
        ] {
            let err = EnumNamed::from_string(name).unwrap_err();
            let got = match &err {
                CantMakeError::EnumNamedFromString(s) => Some(s.clone()),
                _ => None,
            };
            assert_eq!(
                got.as_deref(),
                Some(name),
                "{:?} must map to Err(EnumNamedFromString({:?})), got {:?}",
                name,
                name,
                err
            );
        }
    }

    /// Nested STL vector element class names (the `class_name` carried by
    /// `MarshallerKindStd::Vector` for `Vec<Vec<T>>` and deeper, and the
    /// `Vec<T>::class_name()` of the outer container) must map to
    /// `EnumNamed::Object` (61) without panicking: ROOT 6.32.24 writes a
    /// single `TStreamerSTL` with `fCtype = kObject` for `vector<vector<T>>`
    /// members (observed in tests/stl_containers/stl_containers.root:
    /// `vector<vector<int> >` -> fSTLtype = 1, fCtype = 61).
    ///
    /// The guard is strict (`starts_with("vector<") && ends_with('>')`):
    /// well-formed names of any nesting depth are accepted, while malformed
    /// names such as `"vector<int"` (no closing `>`) are rejected with
    /// `Err(CantMakeError::EnumNamedFromString(_))` (see
    /// `from_string_unknown_or_malformed_returns_error`).
    #[test]
    fn from_string_maps_nested_vector_element_names_to_object() {
        // flat vector element names (as produced for Vec<Vec<T>> branches)
        for name in ["vector<int32_t>", "vector<double>", "vector<string>"] {
            assert_eq!(
                EnumNamed::from_string(name).unwrap(),
                EnumNamed::Object,
                "{:?} must map to EnumNamed::Object (61)",
                name
            );
        }
        // nested vector class names of any depth
        for name in [
            "vector<vector<int32_t>>",
            "vector<vector<double>>",
            "vector<vector<string>>",
            "vector<vector<vector<int32_t>>>",
        ] {
            assert_eq!(
                EnumNamed::from_string(name).unwrap(),
                EnumNamed::Object,
                "{:?} must map to EnumNamed::Object (61)",
                name
            );
        }
        // strictness: a malformed name without a closing '>' must NOT be
        // accepted by the vector guard; from_string returns
        // Err(CantMakeError::EnumNamedFromString(_)) on such inputs instead
        // of panicking.
        assert!(matches!(
            EnumNamed::from_string("vector<int"),
            Err(CantMakeError::EnumNamedFromString(_))
        ));
        assert!(matches!(
            EnumNamed::from_string("vector<vector<int32_t"),
            Err(CantMakeError::EnumNamedFromString(_))
        ));
        // the well-formed forms of the same names DO satisfy the guard
        assert!("vector<int32_t>".starts_with("vector<") && "vector<int32_t>".ends_with('>'));
        assert!(
            "vector<vector<int32_t>>".starts_with("vector<")
                && "vector<vector<int32_t>>".ends_with('>')
        );
    }
}
