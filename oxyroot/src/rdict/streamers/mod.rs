use crate::rbytes::{MarshallerKind, MarshallerKindStd};
use crate::rdict::streamers::streamer_types::StreamerSTL;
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
        MarshallerKind::Struct => {
            todo!()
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
    use crate::rdict::streamers::make_streamer_for_marshaler_type;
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
}
