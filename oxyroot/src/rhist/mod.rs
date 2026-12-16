//! 1-D histograms and axes (`TAxis`, `TH1D`).

pub mod axis;
mod h1;
pub mod h1d;
pub(crate) mod streamers;

pub use axis::TAxis;
pub use h1d::TH1D;
