//! ROOT 6.32.24-faithful `TStreamerInfo::fCheckSum` computation.
//!
//! This module reproduces the checksum that ROOT 6.32.24 stores in the
//! `fCheckSum` field of a `TStreamerInfo` when it builds a streamer from a
//! class dictionary. It implements the streamer-element recomputation
//! flavor of [`TStreamerInfo::GetCheckSum`] (`io/io/src/TStreamerInfo.cxx`,
//! ROOT 6.32.24, line 3291) with `code = kCurrentCheckSum` (mapped to
//! `kLatestCheckSum`), i.e. the value ROOT recomputes from the streamed
//! elements and compares against the `fCheckSum` stored in a file when
//! reading it (`TStreamerInfo::BuildCheck`, `io/io/src/TStreamerInfo.cxx`).
//!
//! # Algorithm (ROOT 6.32.24)
//!
//! `UInt_t id = 0;` then a rolling hash `id = id * 3 + c` (modulo 2^32; the
//! `u32::wrapping_mul`/`wrapping_add` pair reproduces the C++ `UInt_t`
//! wraparound exactly and never panics, even in debug builds):
//!
//! 1. every byte of the class name (`GetName()`);
//! 2. for every base-class element (`TStreamerBase`), in element order: the
//!    bytes of the base class name; when the base class name is known to
//!    oxyroot's streamer database (`DBSTREAMER`), the base class checksum
//!    (`fBaseCheckSum`, `TStreamerElement.cxx:641`) is folded in as well
//!    (`id = id * 3 + base checksum`). Bases whose class is unknown to the
//!    database contribute their name only — ROOT's `BuildCheck` tolerates
//!    the resulting mismatch through its legacy `MatchLegacyCheckSum` /
//!    `CompareContent` fallback;
//! 3. for every other element, in element order:
//!    * the enum sentinel `id = id * 3 + 1` when the element type is
//!      `kEnum` (3) and the type name is not a known ROOT type
//!      (`gROOT->GetType(name) == 0`);
//!    * the bytes of the element (data member) name;
//!    * the bytes of the element type name after `TClassEdit::ResolveTypedef`
//!      and, for STL containers, `TClassEdit::ShortType(type, kDropStlDefault
//!      | kLong64)` normalization (`GetLong64_Name` otherwise);
//!    * for each array dimension `i < fArrayDim`: `id = id * 3 + fMaxIndex[i]`;
//!    * the bytes between `[` and `]` of the element title comment
//!      (`TVirtualStreamerInfo::GetElementCounterStart`).
//!
//! See `TStreamerInfo::GetCheckSum` (`io/io/src/TStreamerInfo.cxx:3291`) and
//! `TClass::GetCheckSum` (`core/meta/src/TClass.cxx:6580`) in the ROOT
//! 6.32.24 sources for the authoritative reference.
//!
//! The module is split into two cohesive submodules (pure code motion):
//!
//! * [`compute`] — the rolling-hash algorithm itself (`fold*` helpers, the
//!   ROOT type/class-name normalization helpers and
//!   [`compute_streamer_info_checksum`] / [`set_streamer_info_checksum`]);
//! * [`tests`] — the unit tests pinning the computed checksums against the
//!   ROOT 6.32.24 values.

pub(crate) mod compute;

#[cfg(test)]
pub(crate) use compute::compute_streamer_info_checksum;
pub(crate) use compute::set_streamer_info_checksum;

#[cfg(test)]
mod tests;
