// Derive-macro write tests, one submodule per LOT (pure code motion out of
// the inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// Gated behind `#[cfg(feature = "derive")]` at the entrypoint so that
// `cargo clippy --workspace --all-targets --no-default-features -- -D warnings`
// stays warning-free without any `#[allow(...)]`.

#[cfg(feature = "derive")]
mod flatevt;
#[cfg(feature = "derive")]
mod mixed;
#[cfg(feature = "derive")]
mod mydata;
#[cfg(feature = "derive")]
mod nested7c;
#[cfg(feature = "derive")]
mod outer;
#[cfg(feature = "derive")]
mod outer6b;
#[cfg(feature = "derive")]
mod sdata;
#[cfg(feature = "derive")]
mod splitstl;
#[cfg(feature = "derive")]
mod vec7c2;
#[cfg(feature = "derive")]
mod vecprims;
