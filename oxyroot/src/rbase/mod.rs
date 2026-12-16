//! ROOT core base types (`TNamed`, `TObjString`, and graphics attribute bases).

mod attaxis;
mod attfill;
mod attline;
mod attmarker;
mod consts;
pub(crate) mod named;
mod object;
mod objstring;

pub(crate) use attaxis::AttAxis;
pub(crate) use attfill::AttFill;
pub(crate) use attline::AttLine;
pub(crate) use attmarker::AttMarker;
pub(crate) use named::Named;
pub(crate) use object::Object;
pub use objstring::TObjString;
