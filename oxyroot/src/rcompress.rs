use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use liblzma::read::XzDecoder;
use liblzma::write::XzEncoder;
use lz4::block::decompress_to_buffer as LZ4_decompress_to_buffer;
use std::io::{Read, Write};
use zstd::bulk::Decompressor;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// The requested compression algorithm is not supported.
    UnsupportedCompressionAlgorithm(i32),
    /// Compression level must be in `1..=9`.
    InvalidCompressionLevel(u8),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "IO error in rcompress: {}", e),
            Error::UnsupportedCompressionAlgorithm(alg) => {
                write!(
                    f,
                    "rcompress: compression algorithm {} is not supported",
                    alg
                )
            }
            Error::InvalidCompressionLevel(level) => {
                write!(
                    f,
                    "rcompress: compression level {} is out of range (expected 1..=9)",
                    level
                )
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::UnsupportedCompressionAlgorithm(_) | Error::InvalidCompressionLevel(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// Compression algorithm and level (`1..=9`) used when writing `.root` files.
///
/// The default is `Compression::Zlib(1)`, matching ROOT's default compression level.
/// Levels outside `1..=9` are rejected with [`Error::InvalidCompressionLevel`] by
/// [`RootFile::set_compression`](crate::RootFile::set_compression),
/// [`RootFile::create_with_compression`](crate::RootFile::create_with_compression),
/// and [`Compression::to_root_code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Compression {
    /// No compression (`fCompress = 0`).
    None,
    /// Zlib compression (`1..=9`, ROOT algorithm `1`).
    Zlib(u8),
    /// LZMA compression (`1..=9`, ROOT algorithm `2`).
    Lzma(u8),
    /// LZ4 compression (`1..=9`, ROOT algorithm `4`).
    Lz4(u8),
    /// Zstandard compression (`1..=9`, ROOT algorithm `5`).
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

// Note: this contains ZL[src][dst] where src and dst are 3 bytes each.
const HEADER_SIZE: usize = 9;

// because each zipped block contains:
// - the size of the input data
// - the size of the compressed data
// where each size is saved on 3 bytes, the maximal size
// of each block can not be bigger than 16Mb.
const K_MAX_COMPRESSED_BLOCK_SIZE: usize = 0xffffff;

#[allow(dead_code)]
#[derive(PartialEq)]
enum Kind {
    #[allow(dead_code)]
    Inherit = -1,
    UseGlobal = 0,
    Zlib = 1,
    Lzma = 2,
    OldCompression = 3,
    LZ4 = 4,
    Zstd = 5,
    UndefinedCompression = 6,
}

// kindOf returns the kind of compression algorithm.
fn kind_of(buf: &[u8]) -> Kind {
    match (buf[0] as char, buf[1] as char) {
        ('Z', 'L') => Kind::Zlib,
        ('X', 'Z') => Kind::Lzma,
        ('L', '4') => Kind::LZ4,
        ('Z', 'S') => Kind::Zstd,
        ('C', 'S') => Kind::OldCompression,

        _ => Kind::UndefinedCompression,
    }
}

/// Decode all sequential ROOT compressed blocks from `src` into `dst`,
/// mirroring ROOT's `R__unzip` (core/zip/src/RZip.cxx) together with the
/// multi-block loop of `TKey::ReadObj` (io/io/src/TKey.cxx).
///
/// Each block is framed by a 9-byte header:
/// - bytes 0..2: magic ('ZL' zlib, 'XZ' lzma, 'L4' lz4, ...),
/// - bytes 3..6: little-endian compressed payload size (excluding the header),
/// - bytes 6..9: little-endian uncompressed block output size.
///
/// Returns the total number of uncompressed bytes written to `dst`.
pub fn decompress(dst: &mut [u8], mut src: &[u8]) -> Result<usize> {
    let total_len = dst.len();
    let mut dst_pos: usize = 0;
    let mut hdr = [0_u8; HEADER_SIZE];

    while dst_pos < total_len {
        if src.len() < HEADER_SIZE {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "not enough source bytes left for a ROOT compressed block header",
            )));
        }
        hdr.copy_from_slice(&src[..HEADER_SIZE]);

        // like ROOT, *srcsize is the total block size including the 9-byte
        // header (R__unzip_header: *srcsize = HDRSIZE + src[3..6]), and the
        // remaining source must hold the whole block (R__unzip:
        // "ibufcnt + HDRSIZE != *srcsize" -> discrepancy in source length).
        let srcsz =
            HEADER_SIZE + (hdr[3] as usize | (hdr[4] as usize) << 8 | (hdr[5] as usize) << 16);
        let tgtsz = hdr[6] as usize | (hdr[7] as usize) << 8 | (hdr[8] as usize) << 16;

        if src.len() < srcsz {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "ROOT compressed block header declares more compressed bytes than available",
            )));
        }
        if dst_pos + tgtsz > total_len {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "ROOT compressed block header declares more output bytes than dst can hold",
            )));
        }

        // the compressed payload follows the 9-byte header; like ROOT's
        // R__unzipZLIB (avail_in = *srcsize - HDRSIZE), the decoder only ever
        // sees exactly the declared payload bytes, so zlib trailing flush
        // padding cannot leak into the next block's header.
        let payload = &src[HEADER_SIZE..srcsz];
        let block_dst = &mut dst[dst_pos..dst_pos + tgtsz];

        match kind_of(hdr.as_ref()) {
            // Inherit / UseGlobal / OldCompression / UndefinedCompression
            // cannot be decoded: report the algorithm code instead of
            // panicking.
            kind @ (Kind::Inherit
            | Kind::UseGlobal
            | Kind::OldCompression
            | Kind::UndefinedCompression) => {
                return Err(Error::UnsupportedCompressionAlgorithm(kind as i32));
            }

            Kind::Zlib => {
                let mut d = ZlibDecoder::new(payload);
                d.read_exact(block_dst)?;
            }
            Kind::Lzma => {
                let mut d = XzDecoder::new(payload);
                d.read_exact(block_dst)?;
            }
            Kind::LZ4 => {
                // LZ4 blocks carry an 8-byte XXH64 checksum right after the
                // 9-byte header (ZipLZ4.cxx kChecksumOffset = 9): the payload
                // to decompress starts 8 bytes into the block payload. A
                // truncated payload (shorter than the checksum) must not be
                // sliced.
                if payload.len() < 8 {
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "ROOT LZ4 compressed block payload is shorter than the 8-byte checksum",
                    )));
                }
                LZ4_decompress_to_buffer(&payload[8..], Some(tgtsz as i32), block_dst)?;
            }
            Kind::Zstd => {
                // ZSTD blocks are plain single ZSTD frames right after the
                // 9-byte header (ZipZSTD.cxx: ZSTD_decompressDCtx over
                // &src[kHeaderSize]), no checksum.
                let mut d = Decompressor::new()?;
                d.decompress_to_buffer(payload, block_dst)?;
            }
        }

        src = &src[srcsz..];
        dst_pos += tgtsz;
    }

    Ok(dst_pos)
}

fn root_compress_algo_level(algo: i32) -> (Kind, i32) {
    let kind = algo / 100;
    let level = algo % 100;
    let kind = match kind {
        0 => Kind::UseGlobal,
        1 => Kind::Zlib,
        2 => Kind::Lzma,
        3 => Kind::OldCompression,
        4 => Kind::LZ4,
        5 => Kind::Zstd,
        _ => Kind::UndefinedCompression,
    };
    (kind, level)
}

/// Write the 9-byte ROOT block header used by every compression algorithm
/// (`R__zipZLIB` / `R__zipLZ4` / `R__zipZSTD`, core/zip/src/RZip.cxx and
/// core/lz4/src/ZipLZ4.cxx, core/zstd/src/ZipZSTD.cxx): 3 bytes of algorithm
/// signature and version, then the compressed payload size and the
/// uncompressed chunk size as 24-bit little-endian.
fn write_block_header(
    block: &mut Vec<u8>,
    magic: [u8; 2],
    version: u8,
    compressed_len: usize,
    uncompressed_len: usize,
) {
    let c = compressed_len as u32;
    let t = uncompressed_len as u32;
    block.push(magic[0]);
    block.push(magic[1]);
    block.push(version);
    block.push((c & 0xff) as u8);
    block.push(((c >> 8) & 0xff) as u8);
    block.push(((c >> 16) & 0xff) as u8);
    block.push((t & 0xff) as u8);
    block.push(((t >> 8) & 0xff) as u8);
    block.push(((t >> 16) & 0xff) as u8);
}

/// Compress `src` into a sequence of ROOT zlib blocks with at most
/// `max_chunk` uncompressed bytes per block. Returns `Ok(None)` if any block
/// would need more than 24 bits for its compressed payload size, which
/// cannot happen for `max_chunk <= K_MAX_COMPRESSED_BLOCK_SIZE`.
fn compress_zlib_blocks(src: &[u8], level: u32, max_chunk: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(src.len() / 2 + HEADER_SIZE);

    for chunk in src.chunks(max_chunk) {
        let mut payload: Vec<u8> = Vec::new();
        {
            let mut e = ZlibEncoder::new(&mut payload, flate2::Compression::new(level));
            e.write_all(chunk).ok()?;
            e.finish().ok()?;
        }
        if payload.len() > K_MAX_COMPRESSED_BLOCK_SIZE || chunk.len() > K_MAX_COMPRESSED_BLOCK_SIZE
        {
            return None;
        }
        write_block_header(&mut out, *b"ZL", 8, payload.len(), chunk.len());
        out.extend_from_slice(&payload);
    }

    Some(out)
}

/// Compress `src` into a sequence of ROOT LZ4 blocks with at most `max_chunk`
/// uncompressed bytes per block, mirroring `R__zipLZ4` (core/lz4/src/ZipLZ4.cxx):
/// each block is a 9-byte header ('L', '4', LZ4 major version 1), the
/// 24-bit LE compressed payload size (`8 + raw LZ4 block length`, i.e. the
/// 8-byte XXH64 checksum plus the raw block), the 24-bit LE uncompressed chunk
/// size, then the 8-byte big-endian XXH64(seed 0) checksum of the raw LZ4
/// block followed by the raw LZ4 block itself (no LZ4 frame header, no
/// prepended size).
///
/// Returns `None` if any block would exceed the 24-bit size fields
/// (`K_MAX_COMPRESSED_BLOCK_SIZE`); the caller then falls back to the
/// uncompressed input.
fn compress_lz4_blocks(src: &[u8], level: i32, max_chunk: usize) -> Option<Vec<u8>> {
    // R__zipLZ4: "if (cxlevel > 9) cxlevel = 9; if (cxlevel >= 4)
    // LZ4_compress_HC(..., cxlevel) else LZ4_compress_default(...)".
    let mode = if level >= 4 {
        lz4::block::CompressionMode::HIGHCOMPRESSION(level)
    } else {
        lz4::block::CompressionMode::FAST(1)
    };

    let mut out: Vec<u8> = Vec::with_capacity(src.len() / 2 + HEADER_SIZE);

    for chunk in src.chunks(max_chunk) {
        // prepend_size = false: ROOT frames the raw LZ4 block itself, the
        // lz4 crate's 4-byte size prefix would corrupt the format.
        let raw = lz4::block::compress(chunk, Some(mode), false).ok()?;
        if raw.len() + 8 > K_MAX_COMPRESSED_BLOCK_SIZE || chunk.len() > K_MAX_COMPRESSED_BLOCK_SIZE
        {
            return None;
        }
        // XXH64(seed 0) over the raw compressed block only, stored in
        // XXH64_canonical_t form (big-endian, see XXH64_canonicalFromHash).
        let checksum = xxhash_rust::xxh64::xxh64(&raw, 0).to_be_bytes();

        write_block_header(&mut out, *b"L4", 1, checksum.len() + raw.len(), chunk.len());
        out.extend_from_slice(&checksum);
        out.extend_from_slice(&raw);
    }

    Some(out)
}

/// Compress `src` into a sequence of ROOT ZSTD blocks with at most `max_chunk`
/// uncompressed bytes per block, mirroring `R__zipZSTD`
/// (core/zstd/src/ZipZSTD.cxx): each block is a 9-byte header ('Z', 'S', 1),
/// the 24-bit LE compressed payload size (the plain ZSTD frame length, no
/// checksum), the 24-bit LE uncompressed chunk size, then the raw ZSTD frame.
///
/// The compression level follows `ZSTD_compressCCtx(..., 2 * cxlevel)` with
/// ROOT's own clamp of `cxlevel` to 9.
///
/// Returns `None` if any block would exceed the 24-bit size fields
/// (`K_MAX_COMPRESSED_BLOCK_SIZE`); the caller then falls back to the
/// uncompressed input.
fn compress_zstd_blocks(src: &[u8], level: i32, max_chunk: usize) -> Option<Vec<u8>> {
    // ZipZSTD.cxx: ZSTD_compressCCtx(..., 2 * cxlevel); R__zipZSTD's caller
    // passes the ROOT level (1..=9), zstd itself clamps to <= 22.
    let zstd_level = level.min(9) * 2;
    let mut compressor = zstd::bulk::Compressor::new(zstd_level).ok()?;

    let mut out: Vec<u8> = Vec::with_capacity(src.len() / 2 + HEADER_SIZE);

    for chunk in src.chunks(max_chunk) {
        let raw = compressor.compress(chunk).ok()?;
        if raw.len() > K_MAX_COMPRESSED_BLOCK_SIZE || chunk.len() > K_MAX_COMPRESSED_BLOCK_SIZE {
            return None;
        }
        write_block_header(&mut out, *b"ZS", 1, raw.len(), chunk.len());
        out.extend_from_slice(&raw);
    }

    Some(out)
}

/// Compress `src` into a sequence of ROOT LZMA blocks with at most `max_chunk`
/// uncompressed bytes per block, mirroring `R__zipLZMA`
/// (core/lzma/src/ZipLZMA.c): each block is a 9-byte header ('X', 'Z', 0),
/// the 24-bit LE compressed payload size (the plain `.xz` stream length), the
/// 24-bit LE uncompressed chunk size, then the raw `.xz` stream (LZMA2
/// filter, CRC64 integrity check) produced at the requested compression
/// level. ROOT's `R__unzipLZMA` decodes the payload with a generic
/// `lzma_stream_decoder`, and `rcompress::decompress` decodes it with
/// `liblzma::read::XzDecoder`, both of which accept any valid `.xz` stream.
///
/// Returns `None` if any block would exceed the 24-bit size fields
/// (`K_MAX_COMPRESSED_BLOCK_SIZE`); the caller then falls back to the
/// uncompressed input.
fn compress_lzma_blocks(src: &[u8], level: i32, max_chunk: usize) -> Option<Vec<u8>> {
    // R__zipLZMA: "if (cxlevel > 9) cxlevel = 9" then
    // lzma_lzma_preset(&opt_lzma2, cxlevel); liblzma maps the preset directly.
    let level = level.clamp(0, 9) as u32;

    let mut out: Vec<u8> = Vec::with_capacity(src.len() / 2 + HEADER_SIZE);

    for chunk in src.chunks(max_chunk) {
        let mut payload: Vec<u8> = Vec::new();
        {
            let mut e = XzEncoder::new(&mut payload, level);
            e.write_all(chunk).ok()?;
            e.finish().ok()?;
        }
        if payload.len() > K_MAX_COMPRESSED_BLOCK_SIZE || chunk.len() > K_MAX_COMPRESSED_BLOCK_SIZE
        {
            return None;
        }
        write_block_header(&mut out, *b"XZ", 0, payload.len(), chunk.len());
        out.extend_from_slice(&payload);
    }

    Some(out)
}

/// Compress `src` the ROOT way for writing, mirroring `R__zip` /
/// `R__zipMultipleAlgorithm` (core/zip/src/RZip.cxx) and the TKey write path
/// (io/io/src/TKey.cxx).
///
/// `compression` is a ROOT `fCompress`-style setting: `alg = compression /
/// 100`, `level = compression % 100` (clamped to 9). `alg == 0` (ROOT legacy
/// zlib, e.g. the `1` written by `RootFile::create`), `alg == 1` (explicit
/// zlib, `101..=109`), `alg == 2` (LZMA, `201..=209`), `alg == 4` (LZ4,
/// `401..=409`) and `alg == 5` (ZSTD, `501..=509`) are supported on write.
/// Any other algorithm with `level > 0` returns
/// [`Error::UnsupportedCompressionAlgorithm`].
///
/// Returns the input verbatim (uncompressed) when `compression <= 0`, when
/// `level == 0`, when compression does not reduce the size (the
/// `nout >= fObjlen` fallback of `TKey::Write`), or when a block would exceed
/// the 24-bit size fields.
pub fn compress(src: Vec<u8>, compression: i32) -> Result<Vec<u8>> {
    if compression <= 0 {
        return Ok(src);
    }

    let (_kind, raw_level) = root_compress_algo_level(compression);
    let alg = compression / 100;
    let level = raw_level.clamp(0, 9);

    if level == 0 {
        return Ok(src);
    }

    let out = match alg {
        0 | 1 => compress_zlib_blocks(&src, level as u32, K_MAX_COMPRESSED_BLOCK_SIZE),
        2 => compress_lzma_blocks(&src, level, K_MAX_COMPRESSED_BLOCK_SIZE),
        4 => compress_lz4_blocks(&src, level, K_MAX_COMPRESSED_BLOCK_SIZE),
        5 => compress_zstd_blocks(&src, level, K_MAX_COMPRESSED_BLOCK_SIZE),
        _ => return Err(Error::UnsupportedCompressionAlgorithm(alg)),
    };

    // TKey.cxx: "if (nout == 0 || nout >= fObjlen) this happens when the
    // buffer cannot be compressed" -> keep the uncompressed bytes. A block
    // that cannot fit the 24-bit size fields takes the same fallback path.
    match out {
        Some(out) if out.len() < src.len() => Ok(out),
        _ => Ok(src),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Error, K_MAX_COMPRESSED_BLOCK_SIZE, compress, compress_lz4_blocks, compress_lzma_blocks,
        compress_zlib_blocks, compress_zstd_blocks, decompress,
    };
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use liblzma::read::XzDecoder;
    use std::io::{Read, Write};

    /// Frame one block the ROOT way: 9-byte header ('Z' 'L' Z_DEFLATED,
    /// 3-byte LE compressed payload size, 3-byte LE uncompressed size)
    /// followed by the zlib-compressed payload.
    fn zlib_block(payload: &[u8]) -> Vec<u8> {
        let mut compressed = Vec::new();
        {
            let mut e = ZlibEncoder::new(&mut compressed, Compression::default());
            e.write_all(payload).unwrap();
            e.finish().unwrap();
        }

        let c = compressed.len();
        let t = payload.len();
        assert!(c < 0x1000000 && t < 0x1000000);

        let mut block = vec![b'Z', b'L', 8];
        block.push((c & 0xff) as u8);
        block.push(((c >> 8) & 0xff) as u8);
        block.push(((c >> 16) & 0xff) as u8);
        block.push((t & 0xff) as u8);
        block.push(((t >> 8) & 0xff) as u8);
        block.push(((t >> 16) & 0xff) as u8);
        block.extend_from_slice(&compressed);
        block
    }

    #[test]
    fn decompress_two_concatenated_zlib_blocks() {
        let payload1: Vec<u8> = (0..300u32).map(|i| (i % 251) as u8).collect();
        let payload2: Vec<u8> = (1000..1500u32).map(|i| (i % 199) as u8).collect();

        let block1 = zlib_block(&payload1);
        let block2 = zlib_block(&payload2);

        let mut src = block1;
        src.extend_from_slice(&block2);

        let mut expected = payload1.clone();
        expected.extend_from_slice(&payload2);

        let mut dst = vec![0_u8; expected.len()];
        let n = decompress(&mut dst, &src).unwrap();

        assert_eq!(n, expected.len());
        assert_eq!(dst, expected);
    }

    #[test]
    fn decompress_single_block() {
        let payload: Vec<u8> = (0..300u32).map(|i| (i % 251) as u8).collect();
        let block = zlib_block(&payload);
        let mut dst = vec![0_u8; payload.len()];
        let n = decompress(&mut dst, &block).unwrap();
        assert_eq!(n, payload.len());
        assert_eq!(dst, payload);
    }

    #[test]
    fn decompress_truncated_source_returns_error() {
        // a block header claiming more payload than available must not panic
        let mut src = vec![b'Z', b'L', 8, 0xff, 0xff, 0xff, 0x01, 0x00, 0x00];
        src.extend_from_slice(&[0_u8; 4]);

        let mut dst = vec![0_u8; 16];
        let err = decompress(&mut dst, &src).unwrap_err();
        assert!(matches!(err, super::Error::Io(_)));
    }

    #[test]
    fn decompress_unsupported_algorithm_returns_error() {
        // 'C','S' -> OldCompression (3) and any unknown magic ->
        // UndefinedCompression (6): both must return an error, not panic.
        // 9-byte header, 4 bytes of payload (srcsz = 13), 1 byte of output.
        let old_compression = vec![b'C', b'S', 0, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let mut dst = vec![0_u8; 1];
        let err = decompress(&mut dst, &old_compression).unwrap_err();
        assert!(
            matches!(err, super::Error::UnsupportedCompressionAlgorithm(3)),
            "'CS' (OldCompression) must map to UnsupportedCompressionAlgorithm(3), got {err:?}"
        );

        let undefined = vec![b'X', b'X', 0, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let mut dst = vec![0_u8; 1];
        let err = decompress(&mut dst, &undefined).unwrap_err();
        assert!(
            matches!(err, super::Error::UnsupportedCompressionAlgorithm(6)),
            "'XX' (UndefinedCompression) must map to UnsupportedCompressionAlgorithm(6), got {err:?}"
        );
    }

    #[test]
    fn decompress_truncated_lz4_checksum_returns_error() {
        // an 'L','4' LZ4 block declaring a 4-byte payload (shorter than the
        // 8-byte XXH64 checksum) must return an IO error, not panic on
        // payload[8..].
        // header: 'L', '4', 1, srcsz-9 = 4 (24-bit LE), tgtsz = 1
        let src = vec![b'L', b'4', 1, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let mut dst = vec![0_u8; 1];
        let err = decompress(&mut dst, &src).unwrap_err();
        assert!(
            matches!(err, super::Error::Io(_)),
            "truncated LZ4 block must yield Error::Io, got {err:?}"
        );
    }

    /// Highly compressible test data.
    fn compressible_payload(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 7) as u8).collect()
    }

    #[test]
    fn compress_produces_root_zlib_header() {
        let src = compressible_payload(4096);
        let out = compress(src.clone(), 101).unwrap();

        // 9-byte header: 'Z', 'L', 8 + 3-byte LE compressed size
        // + 3-byte LE uncompressed size.
        assert_eq!(&out[..3], &[b'Z', b'L', 8]);
        let c = out[3] as usize | (out[4] as usize) << 8 | (out[5] as usize) << 16;
        let t = out[6] as usize | (out[7] as usize) << 8 | (out[8] as usize) << 16;
        assert_eq!(t, src.len());
        assert_eq!(c, out.len() - 9);
        assert!(c < src.len());
    }

    #[test]
    fn compress_roundtrip_legacy_alg() {
        // alg 0 legacy zlib, e.g. RootFile::create's default compression: 1
        let src = compressible_payload(8192);
        let out = compress(src.clone(), 1).unwrap();
        assert!(out.len() < src.len());

        let mut dst = vec![0_u8; src.len()];
        let n = decompress(&mut dst, &out).unwrap();
        assert_eq!(n, src.len());
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_roundtrip_explicit_zlib_levels() {
        for compression in [101, 106, 109, 120] {
            let src = compressible_payload(5000);
            let out = compress(src.clone(), compression).unwrap();
            assert!(out.len() < src.len(), "compression {}", compression);

            let mut dst = vec![0_u8; src.len()];
            let n = decompress(&mut dst, &out).unwrap();
            assert_eq!(n, src.len());
            assert_eq!(dst, src);
        }
    }

    #[test]
    fn compress_level_zero_returns_input_verbatim() {
        let src = compressible_payload(4096);
        // level 0 -> no compression
        assert_eq!(compress(src.clone(), 100).unwrap(), src);
        // compression <= 0 -> no compression
        assert_eq!(compress(src.clone(), 0).unwrap(), src);
        assert_eq!(compress(src.clone(), -101).unwrap(), src);
    }

    #[test]
    fn compress_incompressible_data_returns_input_verbatim() {
        // pseudo-random bytes: zlib cannot reduce them
        let mut src = Vec::with_capacity(65536);
        let mut state = 0x12345678_u32;
        for _ in 0..65536 {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            src.push((state >> 16) as u8);
        }
        let out = compress(src.clone(), 101).unwrap();
        assert_eq!(out, src);
    }

    #[test]
    fn compress_empty_input() {
        let out = compress(vec![], 101).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn compress_unsupported_algorithm_returns_error() {
        let src = compressible_payload(4096);
        // alg 3 = OldCompression, 6+ = unknown: not supported.
        // LZMA (2), LZ4 (4) and ZSTD (5) are supported.
        for compression in [305, 601, 701] {
            let err = compress(src.clone(), compression).unwrap_err();
            assert!(
                matches!(err, Error::UnsupportedCompressionAlgorithm(_)),
                "compression {} -> {:?}",
                compression,
                err
            );
        }
    }

    #[test]
    fn compress_lzma_produces_root_header() {
        let src = compressible_payload(4096);
        let out = compress(src.clone(), 207).unwrap();

        // 9-byte header: 'X', 'Z', 0 + 3-byte LE payload size (plain .xz
        // stream) + 3-byte LE uncompressed size (R__zipLZMA, ZipLZMA.c).
        assert_eq!(&out[..3], &[b'X', b'Z', 0]);
        let c = out[3] as usize | (out[4] as usize) << 8 | (out[5] as usize) << 16;
        let t = out[6] as usize | (out[7] as usize) << 8 | (out[8] as usize) << 16;
        assert_eq!(t, src.len());
        assert_eq!(c, out.len() - 9);
        assert!(c < src.len());

        // the payload must be a valid standalone .xz stream
        let mut dst = vec![0_u8; src.len()];
        let mut d = XzDecoder::new(&out[9..]);
        d.read_exact(&mut dst).unwrap();
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_lzma_roundtrip_all_levels() {
        for compression in [201, 202, 203, 204, 205, 207, 209] {
            let src = compressible_payload(5000);
            let out = compress(src.clone(), compression).unwrap();
            assert!(out.len() < src.len(), "compression {}", compression);

            let mut dst = vec![0_u8; src.len()];
            let n = decompress(&mut dst, &out).unwrap();
            assert_eq!(n, src.len(), "compression {}", compression);
            assert_eq!(dst, src, "compression {}", compression);
        }
    }

    #[test]
    fn compress_lzma_level_zero_returns_input_verbatim() {
        let src = compressible_payload(4096);
        // level 0 -> no compression
        assert_eq!(compress(src.clone(), 200).unwrap(), src);
    }

    #[test]
    fn compress_lzma_incompressible_data_returns_input_verbatim() {
        let mut src = Vec::with_capacity(65536);
        let mut state = 0x12345678_u32;
        for _ in 0..65536 {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            src.push((state >> 16) as u8);
        }
        let out = compress(src.clone(), 207).unwrap();
        assert_eq!(out, src);
    }

    #[test]
    fn compress_lzma_multi_chunk_concatenation_roundtrip() {
        // use a tiny chunk size to exercise multi-block framing without
        // allocating > 16 MB.
        let src = compressible_payload(5000);
        let max_chunk = 1024;
        let out = compress_lzma_blocks(&src, 7, max_chunk).unwrap();

        // number of blocks = ceil(5000 / 1024) = 5
        let mut blocks = 0;
        let mut pos = 0;
        while pos < out.len() {
            assert_eq!(&out[pos..pos + 3], &[b'X', b'Z', 0]);
            let c = out[pos + 3] as usize
                | (out[pos + 4] as usize) << 8
                | (out[pos + 5] as usize) << 16;
            let t = out[pos + 6] as usize
                | (out[pos + 7] as usize) << 8
                | (out[pos + 8] as usize) << 16;
            assert!(t <= max_chunk && t > 0);
            assert!(pos + 9 + c <= out.len());
            pos += 9 + c;
            blocks += 1;
        }
        assert_eq!(blocks, 5);

        // and decompress() must consume the concatenation exactly.
        let mut dst = vec![0_u8; src.len()];
        let n = decompress(&mut dst, &out).unwrap();
        assert_eq!(n, src.len());
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_lz4_produces_root_header_and_checksum() {
        let src = compressible_payload(4096);
        let out = compress(src.clone(), 404).unwrap();

        // 9-byte header: 'L', '4', 1 + 3-byte LE payload size
        // (8-byte checksum + raw LZ4 block) + 3-byte LE uncompressed size.
        assert_eq!(&out[..3], &[b'L', b'4', 1]);
        let c = out[3] as usize | (out[4] as usize) << 8 | (out[5] as usize) << 16;
        let t = out[6] as usize | (out[7] as usize) << 8 | (out[8] as usize) << 16;
        assert_eq!(t, src.len());
        // payload = 8-byte checksum + raw LZ4 block
        assert_eq!(c, out.len() - 9);
        assert!(c >= 8 && c < src.len());

        // the 8-byte checksum is XXH64(seed 0) of the raw LZ4 block
        // (payload[8..]), stored big-endian (XXH64_canonical_t form).
        let raw = &out[17..];
        let expected = xxhash_rust::xxh64::xxh64(raw, 0).to_be_bytes();
        assert_eq!(&out[9..17], &expected[..]);
    }

    #[test]
    fn compress_lz4_roundtrip_all_levels() {
        for compression in [401, 402, 403, 404, 405, 409] {
            let src = compressible_payload(5000);
            let out = compress(src.clone(), compression).unwrap();
            assert!(out.len() < src.len(), "compression {}", compression);

            let mut dst = vec![0_u8; src.len()];
            let n = decompress(&mut dst, &out).unwrap();
            assert_eq!(n, src.len(), "compression {}", compression);
            assert_eq!(dst, src, "compression {}", compression);
        }
    }

    #[test]
    fn compress_lz4_level_zero_returns_input_verbatim() {
        let src = compressible_payload(4096);
        // level 0 -> no compression
        assert_eq!(compress(src.clone(), 400).unwrap(), src);
    }

    #[test]
    fn compress_lz4_incompressible_data_returns_input_verbatim() {
        let mut src = Vec::with_capacity(65536);
        let mut state = 0x12345678_u32;
        for _ in 0..65536 {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            src.push((state >> 16) as u8);
        }
        let out = compress(src.clone(), 404).unwrap();
        assert_eq!(out, src);
    }

    #[test]
    fn compress_lz4_multi_chunk_concatenation_roundtrip() {
        // use a tiny chunk size to exercise multi-block framing without
        // allocating > 16 MB.
        let src = compressible_payload(5000);
        let max_chunk = 1024;
        let out = compress_lz4_blocks(&src, 4, max_chunk).unwrap();

        // number of blocks = ceil(5000 / 1024) = 5
        let mut blocks = 0;
        let mut pos = 0;
        while pos < out.len() {
            assert_eq!(&out[pos..pos + 3], &[b'L', b'4', 1]);
            let c = out[pos + 3] as usize
                | (out[pos + 4] as usize) << 8
                | (out[pos + 5] as usize) << 16;
            let t = out[pos + 6] as usize
                | (out[pos + 7] as usize) << 8
                | (out[pos + 8] as usize) << 16;
            assert!(t <= max_chunk && t > 0);
            // payload holds the 8-byte checksum + the raw LZ4 block
            assert!(c >= 8);
            let raw = &out[pos + 17..pos + 9 + c];
            let checksum = xxhash_rust::xxh64::xxh64(raw, 0).to_be_bytes();
            assert_eq!(&out[pos + 9..pos + 17], &checksum[..]);
            assert!(pos + 9 + c <= out.len());
            pos += 9 + c;
            blocks += 1;
        }
        assert_eq!(blocks, 5);

        // and decompress() must consume the concatenation exactly.
        let mut dst = vec![0_u8; src.len()];
        let n = decompress(&mut dst, &out).unwrap();
        assert_eq!(n, src.len());
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_zstd_produces_root_header() {
        let src = compressible_payload(4096);
        let out = compress(src.clone(), 505).unwrap();

        // 9-byte header: 'Z', 'S', 1 + 3-byte LE payload size (plain ZSTD
        // frame, no checksum) + 3-byte LE uncompressed size.
        assert_eq!(&out[..3], &[b'Z', b'S', 1]);
        let c = out[3] as usize | (out[4] as usize) << 8 | (out[5] as usize) << 16;
        let t = out[6] as usize | (out[7] as usize) << 8 | (out[8] as usize) << 16;
        assert_eq!(t, src.len());
        assert_eq!(c, out.len() - 9);
        assert!(c < src.len());

        // the payload must be a valid standalone ZSTD frame
        let mut dst = vec![0_u8; src.len()];
        let mut d = zstd::bulk::Decompressor::new().unwrap();
        d.decompress_to_buffer(&out[9..], &mut dst).unwrap();
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_zstd_roundtrip_all_levels() {
        for compression in [501, 502, 503, 504, 505, 509] {
            let src = compressible_payload(5000);
            let out = compress(src.clone(), compression).unwrap();
            assert!(out.len() < src.len(), "compression {}", compression);

            let mut dst = vec![0_u8; src.len()];
            let n = decompress(&mut dst, &out).unwrap();
            assert_eq!(n, src.len(), "compression {}", compression);
            assert_eq!(dst, src, "compression {}", compression);
        }
    }

    #[test]
    fn compress_zstd_level_zero_returns_input_verbatim() {
        let src = compressible_payload(4096);
        // level 0 -> no compression
        assert_eq!(compress(src.clone(), 500).unwrap(), src);
    }

    #[test]
    fn compress_zstd_incompressible_data_returns_input_verbatim() {
        let mut src = Vec::with_capacity(65536);
        let mut state = 0x12345678_u32;
        for _ in 0..65536 {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            src.push((state >> 16) as u8);
        }
        let out = compress(src.clone(), 505).unwrap();
        assert_eq!(out, src);
    }

    #[test]
    fn compress_zstd_multi_chunk_concatenation_roundtrip() {
        // use a tiny chunk size to exercise multi-block framing without
        // allocating > 16 MB.
        let src = compressible_payload(5000);
        let max_chunk = 1024;
        let out = compress_zstd_blocks(&src, 5, max_chunk).unwrap();

        // number of blocks = ceil(5000 / 1024) = 5
        let mut blocks = 0;
        let mut pos = 0;
        while pos < out.len() {
            assert_eq!(&out[pos..pos + 3], &[b'Z', b'S', 1]);
            let c = out[pos + 3] as usize
                | (out[pos + 4] as usize) << 8
                | (out[pos + 5] as usize) << 16;
            let t = out[pos + 6] as usize
                | (out[pos + 7] as usize) << 8
                | (out[pos + 8] as usize) << 16;
            assert!(t <= max_chunk && t > 0);
            assert!(pos + 9 + c <= out.len());
            pos += 9 + c;
            blocks += 1;
        }
        assert_eq!(blocks, 5);

        // and decompress() must consume the concatenation exactly.
        let mut dst = vec![0_u8; src.len()];
        let n = decompress(&mut dst, &out).unwrap();
        assert_eq!(n, src.len());
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_lz4_and_zstd_chunk_size_never_exceeds_k_max() {
        assert_eq!(K_MAX_COMPRESSED_BLOCK_SIZE, 0x00ff_ffff);
        // a full-size chunk boundary: src slightly larger than one block
        let src = compressible_payload(K_MAX_COMPRESSED_BLOCK_SIZE + 100);

        for (compression, magic) in [(404, [b'L', b'4', 1]), (505, [b'Z', b'S', 1])] {
            let out = compress(src.clone(), compression).unwrap();
            // two blocks: the first covers K_MAX bytes, the second the remainder
            let c0 = out[3] as usize | (out[4] as usize) << 8 | (out[5] as usize) << 16;
            let t0 = out[6] as usize | (out[7] as usize) << 8 | (out[8] as usize) << 16;
            assert_eq!(
                t0, K_MAX_COMPRESSED_BLOCK_SIZE,
                "compression {}",
                compression
            );
            let pos = 9 + c0;
            assert_eq!(
                &out[pos..pos + 3],
                &magic[..],
                "compression {}",
                compression
            );
            let t1 = out[pos + 6] as usize
                | (out[pos + 7] as usize) << 8
                | (out[pos + 8] as usize) << 16;
            assert_eq!(t1, 100, "compression {}", compression);

            let mut dst = vec![0_u8; src.len()];
            let n = decompress(&mut dst, &out).unwrap();
            assert_eq!(n, src.len(), "compression {}", compression);
            assert_eq!(dst, src, "compression {}", compression);
        }
    }

    #[test]
    fn compress_multi_chunk_concatenation_roundtrip() {
        // use a tiny chunk size to exercise multi-block framing without
        // allocating > 16 MB.
        let src = compressible_payload(5000);
        let max_chunk = 1024;
        let out = compress_zlib_blocks(&src, 6, max_chunk).unwrap();

        // number of blocks = ceil(5000 / 1024) = 5
        let mut blocks = 0;
        let mut pos = 0;
        while pos < out.len() {
            assert_eq!(&out[pos..pos + 3], &[b'Z', b'L', 8]);
            let c = out[pos + 3] as usize
                | (out[pos + 4] as usize) << 8
                | (out[pos + 5] as usize) << 16;
            let t = out[pos + 6] as usize
                | (out[pos + 7] as usize) << 8
                | (out[pos + 8] as usize) << 16;
            assert!(t <= max_chunk && t > 0);
            assert!(pos + 9 + c <= out.len());
            pos += 9 + c;
            blocks += 1;
        }
        assert_eq!(blocks, 5);

        // and decompress() must consume the concatenation exactly.
        let mut dst = vec![0_u8; src.len()];
        let n = decompress(&mut dst, &out).unwrap();
        assert_eq!(n, src.len());
        assert_eq!(dst, src);
    }

    #[test]
    fn compress_chunk_size_never_exceeds_k_max() {
        assert_eq!(K_MAX_COMPRESSED_BLOCK_SIZE, 0x00ff_ffff);
        // a full-size chunk boundary: src slightly larger than one block
        let src = compressible_payload(K_MAX_COMPRESSED_BLOCK_SIZE + 100);
        let out = compress(src.clone(), 101).unwrap();
        // two blocks: the first covers K_MAX bytes, the second the remainder
        let c0 = out[3] as usize | (out[4] as usize) << 8 | (out[5] as usize) << 16;
        let t0 = out[6] as usize | (out[7] as usize) << 8 | (out[8] as usize) << 16;
        assert_eq!(t0, K_MAX_COMPRESSED_BLOCK_SIZE);
        let pos = 9 + c0;
        assert_eq!(&out[pos..pos + 3], &[b'Z', b'L', 8]);
        let t1 =
            out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
        assert_eq!(t1, 100);
        assert_eq!(
            pos + 9
                + (out[pos + 3] as usize
                    | (out[pos + 4] as usize) << 8
                    | (out[pos + 5] as usize) << 16),
            out.len()
        );

        let mut dst = vec![0_u8; src.len()];
        let n = decompress(&mut dst, &out).unwrap();
        assert_eq!(n, src.len());
        assert_eq!(dst, src);
    }

    #[test]
    fn compression_enum_conversions_and_validation() {
        use super::Compression;

        assert_eq!(Compression::default(), Compression::Zlib(1));
        assert_eq!(Compression::None.level(), 0);
        assert_eq!(Compression::Zstd(5).level(), 5);
        assert_eq!(Compression::None.to_string(), "none");
        assert_eq!(Compression::Zlib(1).to_string(), "zlib(1)");
        assert_eq!(Compression::Lzma(7).to_string(), "lzma(7)");
        assert_eq!(Compression::Lz4(4).to_string(), "lz4(4)");
        assert_eq!(Compression::Zstd(5).to_string(), "zstd(5)");

        // Level-0 and non-positive codes decode as None
        for code in [-10, -1, 0, 100, 200, 300, 400, 500] {
            assert_eq!(
                Compression::from_root_code(code).unwrap(),
                Compression::None
            );
            assert_eq!(Compression::try_from(code).unwrap(), Compression::None);
        }

        // Legacy zlib codes 1..=9 map to Zlib(level)
        for level in 1..=9_u8 {
            assert_eq!(
                Compression::from_root_code(i32::from(level)).unwrap(),
                Compression::Zlib(level)
            );
        }

        // Round-trip all supported codecs across levels 1..=9
        assert_eq!(Compression::None.to_root_code().unwrap(), 0);
        for level in 1..=9_u8 {
            let cases = [
                (Compression::Zlib(level), 100 + i32::from(level)),
                (Compression::Lzma(level), 200 + i32::from(level)),
                (Compression::Lz4(level), 400 + i32::from(level)),
                (Compression::Zstd(level), 500 + i32::from(level)),
            ];
            for (comp, code) in cases {
                assert_eq!(comp.to_root_code().unwrap(), code);
                assert_eq!(Compression::from_root_code(code).unwrap(), comp);
                assert_eq!(Compression::try_from(code).unwrap(), comp);
            }
        }

        // Invalid levels on to_root_code
        for bad in [
            Compression::Zlib(0),
            Compression::Zlib(10),
            Compression::Lzma(0),
            Compression::Lz4(10),
            Compression::Zstd(0),
            Compression::Zstd(255),
        ] {
            assert!(matches!(
                bad.to_root_code(),
                Err(Error::InvalidCompressionLevel(_))
            ));
        }

        // Invalid ROOT codes on from_root_code
        for bad_alg in [305, 600, 601] {
            assert!(matches!(
                Compression::from_root_code(bad_alg),
                Err(Error::UnsupportedCompressionAlgorithm(_))
            ));
        }
        for bad_lvl in [10, 110, 299, 410, 599] {
            assert!(matches!(
                Compression::from_root_code(bad_lvl),
                Err(Error::InvalidCompressionLevel(_))
            ));
        }
    }
}
