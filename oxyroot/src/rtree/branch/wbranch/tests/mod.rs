// Unit tests of `wbranch` and its split-preparation half, partitioned by
// theme (pure code motion; all test bodies and assertions are unchanged).

#[cfg(feature = "derive")]
mod common;
mod core;
#[cfg(feature = "derive")]
mod nested;
#[cfg(feature = "derive")]
mod roundtrip;
#[cfg(feature = "derive")]
mod stl_vec;
#[cfg(feature = "derive")]
mod validation;
