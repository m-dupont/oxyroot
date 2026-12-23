pub(crate) use error::Error;
pub(crate) use error::Result;

pub mod consts;
mod error;
pub mod rbuffer;
pub mod wbuffer;

mod header;
mod marshalers;
mod traits;

pub(crate) use crate::rbytes::wbuffer::WBuffer;
pub(crate) use header::Header;
pub(crate) use traits::RVersioner;
pub use traits::{
    Marshaler, MarshallerKind, MarshallerKindStd, NestedStructInfo, StreamerInfoContext,
    StructField, StructVecElement, Unmarshaler, UnmarshalerInto,
};
pub use traits::{ensure_maximum_supported_version, ensure_minimum_supported_version};

#[cfg(test)]
mod tests;
