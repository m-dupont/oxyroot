pub(crate) use crate::error::{Error, Result};

/// Compression algorithm and level (`1..=9`) used when writing `.root` files.
///
/// The default is `Compression::Zlib(1)`, matching ROOT's default compression level.
/// Levels outside `1..=9` are rejected with [`Error::InvalidCompressionLevel`] by
/// [`RootFile::set_compression`](crate::RootFile::set_compression),
/// [`RootFile::create_with_compression`](crate::RootFile::create_with_compression),
/// and [`Compression::to_root_code`].
///
/// `Lzma`, `Lz4`, and `Zstd` are enabled by default via Cargo features of the same name.
/// Disabling default features (`default-features = false`) leaves a 100 % pure-Rust build
/// supporting `None` and `Zlib` (via `miniz_oxide`). When `features = ["parallel"]` is
/// enabled, compressed baskets are compressed in parallel waves via `rayon`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Compression {
    /// No compression (`fCompress = 0`).
    None,
    /// Zlib compression (`1..=9`, ROOT algorithm `1`; uses `miniz_oxide` by default, or
    /// `zlib-ng` when `features = ["zlib-ng"]` is enabled).
    Zlib(u8),
    /// LZMA compression (`1..=9`, ROOT algorithm `2`; requires default feature `lzma`).
    Lzma(u8),
    /// LZ4 compression (`1..=9`, ROOT algorithm `4`; requires default feature `lz4`).
    Lz4(u8),
    /// Zstandard compression (`1..=9`, ROOT algorithm `5`; requires default feature `zstd`).
    ///
    /// Following ROOT's `ZipZSTD.cxx`, the effective `libzstd` level is `2 * level`.
    Zstd(u8),
}

impl Default for Compression {
    fn default() -> Self {
        Self::Zlib(1)
    }
}

impl std::fmt::Display for Compression {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Zlib(level) => write!(f, "zlib({level})"),
            Self::Lzma(level) => write!(f, "lzma({level})"),
            Self::Lz4(level) => write!(f, "lz4({level})"),
            Self::Zstd(level) => write!(f, "zstd({level})"),
        }
    }
}

impl Compression {
    /// Return the compression level (`0` for [`Compression::None`]).
    pub fn level(&self) -> u8 {
        match *self {
            Self::None => 0,
            Self::Zlib(level) | Self::Lzma(level) | Self::Lz4(level) | Self::Zstd(level) => level,
        }
    }

    /// Decode a ROOT `fCompress` integer code (`algorithm * 100 + level`).
    ///
    /// - `code <= 0` or `alg in 0..=5` with `level == 0` maps to [`Compression::None`].
    /// - Legacy codes `1..=9` (`alg == 0`) and explicit `101..=109` (`alg == 1`) map to [`Compression::Zlib`].
    /// - `201..=209` maps to [`Compression::Lzma`].
    /// - `401..=409` maps to [`Compression::Lz4`].
    /// - `501..=509` maps to [`Compression::Zstd`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCompressionAlgorithm`] for `3xx` (`OldCompression` with non-zero level)
    /// or algorithms `> 5`, and [`Error::InvalidCompressionLevel`] if `level > 9`.
    pub fn from_root_code(code: i32) -> Result<Self> {
        if code <= 0 {
            return Ok(Self::None);
        }
        let alg = code / 100;
        let level = code % 100;
        if !(0..=5).contains(&alg) {
            return Err(Error::UnsupportedCompressionAlgorithm(alg));
        }
        if level == 0 {
            return Ok(Self::None);
        }
        if level > 9 {
            return Err(Error::InvalidCompressionLevel(level as u8));
        }
        let level = level as u8;
        match alg {
            0 | 1 => Ok(Self::Zlib(level)),
            2 => Ok(Self::Lzma(level)),
            4 => Ok(Self::Lz4(level)),
            5 => Ok(Self::Zstd(level)),
            _ => Err(Error::UnsupportedCompressionAlgorithm(alg)),
        }
    }

    /// Encode this compression setting as a ROOT `fCompress` integer code.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidCompressionLevel`] if the level is not in `1..=9`.
    pub fn to_root_code(&self) -> Result<i32> {
        let (alg, level) = match *self {
            Self::None => return Ok(0),
            Self::Zlib(level) => (1, level),
            Self::Lzma(level) => (2, level),
            Self::Lz4(level) => (4, level),
            Self::Zstd(level) => (5, level),
        };
        if !(1..=9).contains(&level) {
            return Err(Error::InvalidCompressionLevel(level));
        }
        Ok(alg * 100 + i32::from(level))
    }
}

impl TryFrom<i32> for Compression {
    type Error = Error;

    fn try_from(code: i32) -> Result<Self> {
        Self::from_root_code(code)
    }
}

mod codecs;
pub(crate) use codecs::compress;
pub use codecs::decompress;

#[cfg(test)]
mod tests;
