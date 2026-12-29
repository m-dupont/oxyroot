//! `TTree` and `TBranch` reader/writer abstractions.

pub(crate) mod basket;
pub(crate) mod branch;
pub(crate) mod leaf;
pub(crate) mod streamer_type;
pub(crate) mod tree;
pub(crate) mod wbasket;

pub use branch::Branch;
pub use branch::{JaggedBatch, StringBatch};
pub use tree::ColumnHandle;
pub use tree::DynamicTreeFiller;
pub use tree::RowWriteCtx;
pub use tree::TreeFiller;
