//! 1-D ROOT histograms and axes ([`TAxis`], [`TH1D`]).
//!
//! Interior bins use 0-based Rust/uproot indexing (`0..nbins`), while
//! underflow and overflow are accessed explicitly via [`TH1D::underflow`],
//! [`TH1D::overflow`], and [`TH1D::values_with_flow`].

pub mod axis;
mod h1;
pub mod h1d;
pub(crate) mod streamers;

pub use axis::TAxis;
pub use h1d::TH1D;
