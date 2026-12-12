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

                let mut se =
                    StreamerElement::new(&T::class_name(), EnumNamed::Streamer.into(), 24, 0);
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

    StreamerInfo::new_from_streamerq(T::class_name(), vec![st])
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
        // `make_streamer_for_marshaler_type` names the streamer element and
        // sets its `ename` (the C++ type name ROOT stores in
        // `TStreamerElement::fTypeName`) to the container class name, which
        // is what ROOT writes for a `vector<string>` member
        // (`fTypeName = "vector<string>"`).
        assert_eq!(stl.element.name(), "vector<string>");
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
        assert_eq!(stl.element.name(), "vector<bool>");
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
        assert_eq!(stl.element.name(), "vector<vector<int32_t>>");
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
}
