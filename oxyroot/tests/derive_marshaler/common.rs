//! Shared fixtures for the `derive_marshaler` test modules.

/// A flat struct covering every supported primitive scalar and 1D fixed
/// array shape, used to verify `marshal_field` byte-exactness per field.
#[derive(oxyroot::Marshaler)]
#[oxyroot(class_name = "FlatAll")]
pub(crate) struct FlatAll {
    pub b: bool,
    pub i8_: i8,
    pub u8_: u8,
    pub i16_: i16,
    pub u16_: u16,
    pub i32_: i32,
    pub u32_: u32,
    pub i64_: i64,
    pub u64_: u64,
    pub f32_: f32,
    pub f64_: f64,
    pub arr_f32: [f32; 3],
    pub arr_u16: [u16; 2],
}

/// A manual `Marshaler` impl that does not override `marshal_field` must
/// keep compiling through the default trait method, which returns `Err`.
pub(crate) struct ManualMarshaler;

impl oxyroot::Marshaler for ManualMarshaler {
    fn marshal(&self, _w: &mut oxyroot::WBuffer) -> oxyroot::MarshallerResult<i64> {
        Ok(0)
    }
    fn kind() -> oxyroot::MarshallerKind {
        oxyroot::MarshallerKind::Primitive
    }
    fn class_name() -> String {
        "ManualMarshaler".to_string()
    }
}
