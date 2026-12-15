use crate::rbytes::{MarshallerKind, MarshallerKindStd, StructField};
use crate::rdict::streamers::streamer_types::{StreamerBasicType, StreamerSTL};
use crate::rdict::StreamerElement;
use crate::rdict::{Streamer, StreamerInfo};
use crate::rmeta::{ESTLType, EnumNamed};
use crate::Marshaler;
use log::trace;

pub(crate) mod db;
pub(crate) mod streamer_types;
pub(crate) mod streamers_db_gen_helpers;
mod streamers_db_generated;

/// Map a `Marshaler::class_name()` value-class name (e.g. `int32_t`,
/// `string`, `vector<int32_t>`) to the ROOT type name used in the
/// `TStreamerSTL` proxy-element title built by `TStreamerInfo::Build`
/// (`io/io/src/TStreamerInfo.cxx`): `TDataType::GetTypeName(proxy.GetType())`
/// for basic types, or `proxy->GetValueClass()->GetName()` for class types.
///
/// The title is purely cosmetic (it does not affect the collection-proxy
/// checksum, which folds only the canonicalized class name), but matching it
/// byte-for-byte keeps oxyroot-written records indistinguishable from
/// ROOT-written ones.
fn value_class_name(class_name: &str) -> &str {
    match class_name {
        "int8_t" => "Char_t",
        "uint8_t" => "UChar_t",
        "int16_t" => "Short_t",
        "uint16_t" => "UShort_t",
        "int32_t" => "Int_t",
        "uint32_t" => "UInt_t",
        "int64_t" => "Long64_t",
        "uint64_t" => "ULong64_t",
        "float" => "Float_t",
        "double" => "Double_t",
        "bool" => "Bool_t",
        // Class types (`string`, nested `vector<...>`): ROOT's collection
        // proxy has a value class whose name is identical to the value
        // class name oxyroot records in `class_name`.
        _ => class_name,
    }
}

/// Map a ROOT C++ builtin type name (as recorded in
/// [`StructField::root_type`]) to the oxyroot [`EnumNamed`] ctype and its
/// element size in bytes.
///
/// The mapping matches what ROOT 6.40.06 writes for a plain C++ struct of
/// builtin members (verified empirically with a `bool`/`int`/`float`/`double`/
/// `float arr[4]` struct dumped from a ROOT-written file: `TStreamerBasicType`
/// `fType` = 18 (`kBool`), 3 (`kInt`), 5 (`kFloat`), 8 (`kDouble`)).
fn basic_type_info(root_type: &str) -> Option<(EnumNamed, i32)> {
    match root_type {
        "bool" => Some((EnumNamed::Bool, 1)),
        "int8_t" | "Char_t" => Some((EnumNamed::Char, 1)),
        "uint8_t" | "UChar_t" => Some((EnumNamed::UChar, 1)),
        "int16_t" | "Short_t" => Some((EnumNamed::Short, 2)),
        "uint16_t" | "UShort_t" => Some((EnumNamed::UShort, 2)),
        "int32_t" | "int" | "Int_t" => Some((EnumNamed::Int, 4)),
        "uint32_t" | "unsigned int" | "UInt_t" => Some((EnumNamed::UInt, 4)),
        "int64_t" | "Long64_t" => Some((EnumNamed::Long64, 8)),
        "uint64_t" | "ULong64_t" => Some((EnumNamed::ULong64, 8)),
        "float" | "Float_t" => Some((EnumNamed::Float, 4)),
        "double" | "Double_t" => Some((EnumNamed::Double, 8)),
        _ => None,
    }
}

/// Build the `TStreamerInfo` of a flat custom struct (primitive fields and 1D
/// fixed-size arrays of primitives only) from its field descriptors.
///
/// The record mirrors what ROOT 6.40.06 writes for an equivalent plain C++
/// struct (verified empirically, see the module tests):
///
/// * one `TStreamerBasicType` element per field, in declaration order;
/// * scalar field: `fType` = the basic ctype (e.g. 3 `kInt`, 18 `kBool`),
///   `fArrayDim = 0`, `fArrayLength = 0`, `fMaxIndex = [0; 5]`,
///   `fSize` = element size;
/// * `[T; N]` field: `fType` = `kOffsetL (20) + basic ctype` (e.g. 25 for
///   `float[4]`), `fArrayDim = 1`, `fArrayLength = N`, `fMaxIndex = [N, 0,
///   0, 0, 0]`, `fSize = N * element size`;
/// * `fTypeName` (`ename`) keeps the C++ type name (ROOT does not resolve
///   typedefs on write for builtin members: `int`, `float`, `double`, `bool`,
///   `int8_t`, ...);
/// * `fClassVersion = 1`, the class version ROOT reports for a foreign struct
///   built by its dictionary (`TClass::GetClass("MyData")->GetClassVersion()
///   == 1`, verified in the ROOT 6.40.06 REPL);
/// * `fCheckSum` computed by [`compute_streamer_info_checksum`], which folds
///   the class name, then per element the member name, the `ResolveTypedef`-
///   resolved type name and the array dimensions — bit-for-bit equal to
///   ROOT's `TClass::GetCheckSum()` (verified: 1374275442 for the reference
///   `MyData` struct above).
pub(crate) fn make_struct_streamer_info(class_name: &str, fields: &[StructField]) -> StreamerInfo {
    let elems = fields
        .iter()
        .map(|f| {
            let (basic, elem_size) = basic_type_info(f.root_type).unwrap_or_else(|| {
                panic!(
                    "unsupported struct field type '{}' for field '{}' of struct {}",
                    f.root_type, f.name, class_name
                )
            });

            let (etype, arr_dim, arr_len, max_idx, esize) = match f.array_len {
                None => (crate::rmeta::Enum::Named(basic), 0, 0, [0; 5], elem_size),
                Some(n) => {
                    let n = i32::try_from(n).unwrap_or_else(|_| {
                        panic!(
                            "struct field '{}' of struct {}: array length {} exceeds i32",
                            f.name, class_name, n
                        )
                    });
                    let offset_l = EnumNamed::OffsetL.to_i32().unwrap();
                    (
                        // kOffsetL + basic ctype, e.g. 20 + 5 = 25 for float[N]
                        crate::rmeta::Enum::Int(offset_l + basic.to_i32().unwrap()),
                        1,
                        n,
                        [n, 0, 0, 0, 0],
                        n * elem_size,
                    )
                }
            };

            let mut element = StreamerElement::new(f.name, etype, esize, 0);
            element.ename = f.root_type.to_string();
            element.arr_dim = arr_dim;
            element.arr_len = arr_len;
            element.max_idx = max_idx;
            // fSize holds the FULL data-member length on file (TStreamerElement
            // v2+ semantics, see TStreamerElement::Streamer reading path and
            // the empirical dump: float arr[4] -> fSize = 16).
            element.esize = esize;

            Streamer::BasicType(StreamerBasicType { element })
        })
        .collect::<Vec<Streamer>>();

    // fClassVersion = 1: the class version ROOT reports for a foreign struct
    // built by its dictionary (verified `TClass::GetClass("MyData")->
    // GetClassVersion() == 1` in the ROOT 6.40.06 REPL).
    StreamerInfo::new_from_streamerq_with_clsver(class_name.to_string(), elems, 1)
}

pub(crate) fn make_streamer_for_marshaler_type<T: Marshaler>() -> StreamerInfo {
    let st = match T::kind() {
        MarshallerKind::Primitive => {
            todo!()
        }
        MarshallerKind::Array { .. } => {
            todo!()
        }
        MarshallerKind::Slice { std } => match std {
            MarshallerKindStd::Vector { class_name } => {
                trace!(
                    ";make_streamer_for_marshaler_type.slice.vector:{:?}",
                    T::class_name()
                );
                trace!(
                    ";make_streamer_for_marshaler_type.slice.value:{:?}",
                    class_name
                );
                let ename = T::class_name();
                let etype = EnumNamed::from_string(&class_name).unwrap();

                // ROOT writes the single `TStreamerSTL` element of a
                // collection-proxy `TStreamerInfo` (built in
                // `TStreamerInfo::Build`, `io/io/src/TStreamerInfo.cxx`) as
                // `TStreamerSTL("This", "<T> Used to call the proper
                // TStreamerInfo case", 0, <class name>, ...)`:
                //
                // * the element name `"This"` is the marker
                //   `TFile::ReadStreamerInfo` uses to recognise an STL record
                //   (`io/io/src/TFile.cxx`: `isstl = element->GetName() ==
                //   "This"`); without it the record is treated as a regular
                //   class and rejected with `illegal uid=-2`,
                // * the title `<T> Used to call the proper TStreamerInfo
                //   case` (T = the value-class name, e.g. `Int_t`, `string`)
                //   is the exact ROOT `TStreamerInfo::Build` title,
                // * `ename` (ROOT `TStreamerElement::fTypeName`) keeps the
                //   container class name, which is what the checksum folds
                //   (collection-proxy checksums fold only the canonicalized
                //   class name, so neither the name nor the title affects
                //   `fCheckSum`).
                let mut se = StreamerElement::new("This", EnumNamed::Streamer.into(), 24, 0);
                se.named = se.named.with_title(format!(
                    "<{}> Used to call the proper TStreamerInfo case",
                    value_class_name(&class_name)
                ));
                se.ename = ename;

                let si = StreamerSTL {
                    element: se,
                    vtype: ESTLType::STLvector,
                    ctype: etype.into(),
                };
                Streamer::Stl(si)
            }
        },
        MarshallerKind::String => {
            todo!()
        }
        MarshallerKind::Struct { fields } => {
            return make_struct_streamer_info(&T::class_name(), &fields);
        }
    };

    // ROOT (6.32.24 and 6.40.06, on both libstdc++ and libc++) writes STL
    // collection-proxy StreamerInfos (vector<int>, vector<string>, ...) with
    // fClassVersion = 6 (verified with TClass::GetClass("vector<int>")
    // -> GetClassVersion() == 6 in both ROOT builds). A record carrying
    // clsver = 0 (the Default-derived value) is rejected by
    // TFile::ReadStreamerInfo with "illegal uid=-2", so dynamically
    // generated STL vector streamers must carry class version 6.
    //
    // The checksum is NOT affected by fClassVersion: ROOT's
    // TStreamerInfo::GetCheckSum recomputation only hashes the streamer
    // elements, so the values computed by compute_streamer_info_checksum
    // (9976712 for vector<int>, 269382332 for vector<string>) are
    // preserved bit-for-bit.
    StreamerInfo::new_from_streamerq_with_clsver(T::class_name(), vec![st], 6)
}

#[cfg(test)]
mod tests {
    use crate::rbytes::StructField;
    use crate::rdict::streamers::make_streamer_for_marshaler_type;
    use crate::rdict::streamers::make_struct_streamer_info;
    use crate::rdict::streamers::streamer_types::StreamerSTL;
    use crate::rdict::{Streamer, StreamerInfo};
    use crate::rmeta::{ESTLType, Enum, EnumNamed};
    use crate::root::traits::{Named, Object};

    /// Extract the single `Streamer::Stl` element of a `StreamerInfo` produced
    /// by `make_streamer_for_marshaler_type` for a `Vec<T>` branch.
    fn single_stl(si: &StreamerInfo) -> (&StreamerSTL, &Streamer) {
        assert_eq!(si.elems.list.len(), 1, "one streamer element expected");
        match &si.elems.list[0] {
            Streamer::Stl(stl) => (stl, &si.elems.list[0]),
            other => panic!("expected Streamer::Stl, got class {}", other.class()),
        }
    }

    /// Assert that `vtype` is `ESTLType::STLvector` (ROOT `kSTLvector = 1`).
    /// `ESTLType` derives neither `PartialEq` nor `ToPrimitive`, so the
    /// variant is matched directly.
    fn assert_vtype_is_stl_vector(vtype: &ESTLType) {
        assert!(
            matches!(vtype, ESTLType::STLvector),
            "vtype must be ESTLType::STLvector (ROOT kSTLvector = 1), got {:?}",
            vtype
        );
    }

    /// `make_streamer_for_marshaler_type::<Vec<String>>()` must succeed (no
    /// panic) and produce a `TStreamerSTL` with `vtype = STLvector` and
    /// `ctype = EnumNamed::Object` (61), matching what ROOT 6.32.24 writes
    /// for `vector<string>` members (fSTLtype = 1, fCtype = 61, observed in
    /// ROOT-written files such as tests/stl_containers/stl_containers.root).
    #[test]
    fn make_streamer_for_vec_string_matches_root_6_32_24() {
        let si = make_streamer_for_marshaler_type::<Vec<String>>();
        assert_eq!(si.name(), "vector<string>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype); // ROOT::kSTLvector = 1
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<string> ctype must be kObject (61) as written by ROOT"
        );
        // `make_streamer_for_marshaler_type` names the streamer element
        // `"This"` (the marker `TFile::ReadStreamerInfo` uses to recognise an
        // STL record) and sets its `ename` (the C++ type name ROOT stores in
        // `TStreamerElement::fTypeName`) to the container class name, which
        // is what ROOT writes for a `vector<string>` member
        // (`fTypeName = "vector<string>"`).
        assert_eq!(stl.element.name(), "This");
        assert_eq!(
            stl.element.title(),
            "<string> Used to call the proper TStreamerInfo case"
        );
        assert_eq!(stl.element.ename, "vector<string>");
    }

    /// `make_streamer_for_marshaler_type::<Vec<bool>>()` must succeed (no
    /// panic) and produce a `TStreamerSTL` with `vtype = STLvector` and
    /// `ctype = EnumNamed::Bool` (18), matching ROOT 6.32.24's
    /// `TStreamerSTL` proxy constructor (`fCtype = proxy.GetType()` for the
    /// basic type bool).
    #[test]
    fn make_streamer_for_vec_bool_matches_root_6_32_24() {
        let si = make_streamer_for_marshaler_type::<Vec<bool>>();
        assert_eq!(si.name(), "vector<bool>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype); // ROOT::kSTLvector = 1
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Bool),
            "vector<bool> ctype must be kBool (18) as written by ROOT"
        );
        assert_eq!(stl.element.name(), "This");
        assert_eq!(
            stl.element.title(),
            "<Bool_t> Used to call the proper TStreamerInfo case"
        );
        assert_eq!(stl.element.ename, "vector<bool>");
    }

    /// `make_streamer_for_marshaler_type` must succeed (no panic) for nested
    /// `Vec<Vec<T>>` and produce a `TStreamerSTL` with `vtype = STLvector`
    /// and `ctype = EnumNamed::Object` (61), matching ROOT 6.32.24: the
    /// `vector<vector<int> >` StreamerInfo observed in
    /// tests/stl_containers/stl_containers.root carries one TStreamerSTL
    /// element with fSTLtype = 1 (kSTLvector) and fCtype = 61 (kObject),
    /// because the collection proxy's value class (`vector<int>`) is a
    /// non-pointer class (TStreamerElement.cxx proxy constructor).
    #[test]
    fn make_streamer_for_nested_vec_matches_root_6_32_24() {
        // Vec<Vec<i32>>: element class_name "vector<int32_t>" must resolve
        // to Object (61) instead of panicking in EnumNamed::from_string.
        let si = make_streamer_for_marshaler_type::<Vec<Vec<i32>>>();
        assert_eq!(si.name(), "vector<vector<int32_t>>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype); // ROOT::kSTLvector = 1
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<vector<int32_t>> ctype must be kObject (61) as written by ROOT"
        );
        assert_eq!(stl.element.name(), "This");
        assert_eq!(
            stl.element.title(),
            "<vector<int32_t>> Used to call the proper TStreamerInfo case"
        );
        assert_eq!(stl.element.ename, "vector<vector<int32_t>>");

        // Vec<Vec<f64>>
        let si = make_streamer_for_marshaler_type::<Vec<Vec<f64>>>();
        assert_eq!(si.name(), "vector<vector<double>>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype);
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<vector<double>> ctype must be kObject (61) as written by ROOT"
        );

        // Vec<Vec<String>>
        let si = make_streamer_for_marshaler_type::<Vec<Vec<String>>>();
        assert_eq!(si.name(), "vector<vector<string>>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype);
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<vector<string>> ctype must be kObject (61) as written by ROOT"
        );
    }

    /// STL collection-proxy `TStreamerInfo` records must carry
    /// `fClassVersion = 6`, the class version ROOT reports for
    /// `vector<int>` / `vector<string>` proxies (verified with
    /// `TClass::GetClass("vector<int>")->GetClassVersion() == 6` in both
    /// ROOT 6.32.24 and ROOT 6.40.06, on `libstdc++` and `libc++`). A
    /// record with the `Default`-derived `clsver = 0` is rejected by
    /// `TFile::ReadStreamerInfo` with `illegal uid=-2`.
    #[test]
    fn make_streamer_for_vec_carries_clsver_6() {
        for si in [
            make_streamer_for_marshaler_type::<Vec<i32>>(),
            make_streamer_for_marshaler_type::<Vec<String>>(),
            make_streamer_for_marshaler_type::<Vec<Vec<i32>>>(),
        ] {
            assert_eq!(
                si.clsver(),
                6,
                "{} StreamerInfo clsver must be 6 (ROOT proxy class version), got {}",
                si.name(),
                si.clsver()
            );
        }
    }

    /// The `clsver = 6` change must not perturb the ROOT-computed
    /// `fCheckSum`: `vector<int>` = 9976712 and `vector<string>` = 269382332
    /// (measured with `TClass::GetCheckSum()` in the ROOT 6.32.24 REPL),
    /// bit-for-bit identical to `compute_streamer_info_checksum`.
    #[test]
    fn make_streamer_for_vec_checksum_parity_with_clsver_6() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        let vi = make_streamer_for_marshaler_type::<Vec<i32>>();
        assert_eq!(vi.clsver(), 6);
        assert_eq!(vi.chksum(), 9976712);
        assert_eq!(
            compute_streamer_info_checksum("vector<int>", &vi.elems.list),
            9976712
        );

        let vs = make_streamer_for_marshaler_type::<Vec<String>>();
        assert_eq!(vs.clsver(), 6);
        assert_eq!(vs.chksum(), 269382332);
        assert_eq!(
            compute_streamer_info_checksum("vector<string>", &vs.elems.list),
            269382332
        );
    }

    // ------------------------------------------------------------------
    // Flat custom struct TStreamerInfo (Lot 5b1)
    // ------------------------------------------------------------------

    /// A flat custom struct field descriptor for the unit tests: the ROOT
    /// C++ type name is written directly (as `#[derive(Marshaler)]` would
    /// generate it), so the struct builder can be tested without the derive.
    fn field(name: &'static str, root_type: &'static str, array_len: Option<usize>) -> StructField {
        StructField {
            name,
            root_type,
            array_len,
        }
    }

    /// `make_struct_streamer_info` must produce one `TStreamerBasicType`
    /// element per field with the exact `fType` / `fSize` / array metadata
    /// ROOT 6.40.06 writes for the equivalent C++ struct (empirical dump of a
    /// ROOT-written file: `bool` -> 18 size 1, `int` -> 3 size 4, `float` ->
    /// 5 size 4, `double` -> 8 size 8, `float arr[4]` -> 25 (`kOffsetL` 20 +
    /// 5) size 16 with `fArrayDim = 1`, `fArrayLength = 4`,
    /// `fMaxIndex = [4, 0, 0, 0, 0]`).
    #[test]
    fn make_struct_streamer_info_matches_root_6_40_06() {
        let fields = vec![
            field("b", "bool", None),
            field("i", "int", None),
            field("f", "float", None),
            field("d", "double", None),
            field("arr", "float", Some(4)),
        ];
        let si = make_struct_streamer_info("MyData", &fields);

        assert_eq!(si.name(), "MyData");
        // ROOT reports class version 1 for a foreign struct built by its
        // dictionary (TClass::GetClass("MyData")->GetClassVersion() == 1).
        assert_eq!(si.clsver(), 1);
        assert_eq!(si.elems.list.len(), 5, "one element per field");

        // (name, fType, fTypeName, fSize) as recorded on file by ROOT 6.40.06.
        let expected = [
            ("b", 18, "bool", 1),     // kBool
            ("i", 3, "int", 4),       // kInt
            ("f", 5, "float", 4),     // kFloat
            ("d", 8, "double", 8),    // kDouble
            ("arr", 25, "float", 16), // kOffsetL + kFloat, full member length
        ];
        for (s, (ename, etype, ename_ty, esize)) in si.elems.list.iter().zip(expected.iter()) {
            let el = s.element();
            assert_eq!(el.name(), *ename, "element name");
            assert_eq!(el.etype().to_i32(), *etype, "element {} fType", ename);
            assert_eq!(el.esize, *esize, "element {} fSize", ename);
            assert_eq!(el.ename, *ename_ty, "element {} fTypeName", ename);
        }

        // Scalar fields: no array metadata.
        let scalar = si.elems.list[0].element();
        assert_eq!(scalar.arr_dim, 0);
        assert_eq!(scalar.arr_len, 0);
        assert_eq!(scalar.max_idx, [0; 5]);

        // Array field: kOffsetL-based fType, fArrayDim = 1, fArrayLength = 4,
        // fMaxIndex = [4, 0, 0, 0, 0], fSize = 4 * 4 = 16.
        let arr = si.elems.list[4].element();
        assert_eq!(arr.etype(), &Enum::Int(25));
        assert_eq!(arr.arr_dim, 1);
        assert_eq!(arr.arr_len, 4);
        assert_eq!(arr.max_idx, [4, 0, 0, 0, 0]);
        assert_eq!(arr.esize, 16);
    }

    /// Every supported primitive field type must map to the ROOT ctype and
    /// element size ROOT writes for the corresponding C++ member.
    #[test]
    fn make_struct_streamer_info_all_primitive_types() {
        let fields = vec![
            field("f_b", "bool", None),
            field("f_i8", "int8_t", None),
            field("f_u8", "uint8_t", None),
            field("f_i16", "int16_t", None),
            field("f_u16", "uint16_t", None),
            field("f_i32", "int", None),
            field("f_u32", "unsigned int", None),
            field("f_i64", "int64_t", None),
            field("f_u64", "uint64_t", None),
            field("f_f32", "float", None),
            field("f_f64", "double", None),
        ];
        let si = make_struct_streamer_info("AllPrims", &fields);
        assert_eq!(si.elems.list.len(), fields.len());

        // (fType, fSize) per ROOT TDataType codes.
        let expected: [(&str, i32, i32); 11] = [
            ("f_b", 18, 1),   // bool
            ("f_i8", 1, 1),   // int8_t
            ("f_u8", 11, 1),  // uint8_t
            ("f_i16", 2, 2),  // int16_t
            ("f_u16", 12, 2), // uint16_t
            ("f_i32", 3, 4),  // int
            ("f_u32", 13, 4), // unsigned int
            ("f_i64", 16, 8), // int64_t
            ("f_u64", 17, 8), // uint64_t
            ("f_f32", 5, 4),  // float
            ("f_f64", 8, 8),  // double
        ];
        for (s, (ename, etype, esize)) in si.elems.list.iter().zip(expected.iter()) {
            let el = s.element();
            assert_eq!(el.name(), *ename, "element name");
            assert_eq!(el.etype().to_i32(), *etype, "fType of {}", ename);
            assert_eq!(el.esize, *esize, "fSize of {}", ename);
            assert_eq!(el.arr_dim, 0);
        }
    }

    /// A `u16[3]` array field must carry `fType = kOffsetL (20) + kUShort
    /// (12) = 32`, `fSize = 3 * 2 = 6`, `fArrayDim = 1`, `fArrayLength = 3`,
    /// `fMaxIndex = [3, 0, 0, 0, 0]`.
    #[test]
    fn make_struct_streamer_info_array_field_u16() {
        let fields = vec![field("a", "uint16_t", Some(3))];
        let si = make_struct_streamer_info("ArrU16", &fields);
        let el = si.elems.list[0].element();
        assert_eq!(el.etype(), &Enum::Int(32));
        assert_eq!(el.esize, 6);
        assert_eq!(el.arr_dim, 1);
        assert_eq!(el.arr_len, 3);
        assert_eq!(el.max_idx, [3, 0, 0, 0, 0]);
        assert_eq!(el.ename, "uint16_t");
    }

    /// The checksum of the reference struct must be bit-for-bit equal to the
    /// ROOT-computed value (1374275442, measured with `TClass::GetCheckSum()`
    /// in the ROOT 6.40.06 REPL), for both the `MyData` spelling and the
    /// custom-name spelling (the checksum folds the class name, so it must
    /// change when the class name changes).
    #[test]
    fn make_struct_streamer_info_checksum_parity_with_root() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        let fields = vec![
            field("b", "bool", None),
            field("i", "int", None),
            field("f", "float", None),
            field("d", "double", None),
            field("arr", "float", Some(4)),
        ];
        let si = make_struct_streamer_info("MyData", &fields);
        assert_eq!(si.chksum(), 1374275442);
        assert_eq!(
            compute_streamer_info_checksum("MyData", &si.elems.list),
            1374275442
        );

        // Same field layout, different class name: the checksum must follow
        // the class name exactly (ROOT folds the name first).
        let si2 = make_struct_streamer_info("CustomName", &fields);
        assert_ne!(
            si2.chksum(),
            1374275442,
            "class name must fold into the checksum"
        );
        assert_eq!(
            compute_streamer_info_checksum("CustomName", &si2.elems.list),
            si2.chksum()
        );
    }
}
