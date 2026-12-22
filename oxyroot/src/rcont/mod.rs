//! ROOT container types ([`ReaderList`], [`TMap`]).
pub(crate) mod array;
pub(crate) mod list;
pub(crate) mod objarray;
#[cfg(test)]
mod tests;
pub mod tmap;

pub(crate) use array::ArrayD;
pub use list::ReaderList;
pub use tmap::TMap;
