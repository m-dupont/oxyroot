use super::Error::UnsupportedCompressionAlgorithm;
use super::{Error, Result};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
#[cfg(feature = "lzma")]
use liblzma::read::XzDecoder;
#[cfg(feature = "lzma")]
use liblzma::write::XzEncoder;
#[cfg(feature = "lz4")]
use lz4::block::decompress_to_buffer as LZ4_decompress_to_buffer;
#[cfg(feature = "zstd")]
use std::cell::RefCell;
use std::io::{Read, Write};
#[cfg(feature = "zstd")]
use zstd::bulk::{Compressor, Decompressor};

#[cfg(feature = "zstd")]
thread_local! {
    static ZSTD_DECOMPRESSOR: RefCell<Option<Decompressor<'static>>> =
        const { RefCell::new(None) };
    static ZSTD_COMPRESSOR: RefCell<Option<(i32, Compressor<'static>)>> =
        const { RefCell::new(None) };
}

// Note: this contains ZL[src][dst] where src and dst are 3 bytes each.
pub(crate) const HEADER_SIZE: usize = 9;

// because each zipped block contains:
// - the size of the input data
// - the size of the compressed data
// where each size is saved on 3 bytes, the maximal size
// of each block can not be bigger than 16Mb.
pub(crate) const K_MAX_COMPRESSED_BLOCK_SIZE: usize = 0xffffff;

#[allow(dead_code)]
#[derive(PartialEq)]
pub(crate) enum Kind {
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
                return Err(UnsupportedCompressionAlgorithm(kind as i32));
            }

            Kind::Zlib => {
                let mut d = ZlibDecoder::new(payload);
                d.read_exact(block_dst)?;
            }
            Kind::Lzma => {
                #[cfg(feature = "lzma")]
                {
                    let mut d = XzDecoder::new(payload);
                    d.read_exact(block_dst)?;
                }
                #[cfg(not(feature = "lzma"))]
                {
                    let _ = (payload, block_dst);
                    return Err(UnsupportedCompressionAlgorithm(Kind::Lzma as i32));
                }
            }
            Kind::LZ4 => {
                #[cfg(feature = "lz4")]
                {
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
                #[cfg(not(feature = "lz4"))]
                {
                    let _ = (payload, block_dst);
                    return Err(UnsupportedCompressionAlgorithm(Kind::LZ4 as i32));
                }
            }
            Kind::Zstd => {
                #[cfg(feature = "zstd")]
                {
                    // ZSTD blocks are plain single ZSTD frames right after the
                    // 9-byte header (ZipZSTD.cxx: ZSTD_decompressDCtx over
                    // &src[kHeaderSize]), no checksum.
                    ZSTD_DECOMPRESSOR.with(|cell| -> Result<()> {
                        let mut guard = cell.borrow_mut();
                        let d = match guard.as_mut() {
                            Some(d) => d,
                            None => guard.insert(Decompressor::new()?),
                        };
                        d.decompress_to_buffer(payload, block_dst)?;
                        Ok(())
                    })?;
                }
                #[cfg(not(feature = "zstd"))]
                {
                    let _ = (payload, block_dst);
                    return Err(UnsupportedCompressionAlgorithm(Kind::Zstd as i32));
                }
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
pub(crate) fn compress_zlib_blocks(src: &[u8], level: u32, max_chunk: usize) -> Option<Vec<u8>> {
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
#[cfg(feature = "lz4")]
pub(crate) fn compress_lz4_blocks(src: &[u8], level: i32, max_chunk: usize) -> Option<Vec<u8>> {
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
#[cfg(feature = "zstd")]
pub(crate) fn compress_zstd_blocks(src: &[u8], level: i32, max_chunk: usize) -> Option<Vec<u8>> {
    // ZipZSTD.cxx: ZSTD_compressCCtx(..., 2 * cxlevel); R__zipZSTD's caller
    // passes the ROOT level (1..=9), zstd itself clamps to <= 22.
    let zstd_level = level.min(9) * 2;
    let mut out: Vec<u8> = Vec::with_capacity(src.len() / 2 + HEADER_SIZE);

    ZSTD_COMPRESSOR.with(|cell| -> Option<()> {
        let mut guard = cell.borrow_mut();
        let (cached_level, compressor) = match guard.as_mut() {
            Some(entry) => entry,
            None => guard.insert((zstd_level, Compressor::new(zstd_level).ok()?)),
        };
        if *cached_level != zstd_level {
            compressor.set_compression_level(zstd_level).ok()?;
            *cached_level = zstd_level;
        }

        for chunk in src.chunks(max_chunk) {
            let raw = compressor.compress(chunk).ok()?;
            if raw.len() > K_MAX_COMPRESSED_BLOCK_SIZE || chunk.len() > K_MAX_COMPRESSED_BLOCK_SIZE
            {
                return None;
            }
            write_block_header(&mut out, *b"ZS", 1, raw.len(), chunk.len());
            out.extend_from_slice(&raw);
        }

        Some(())
    })?;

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
#[cfg(feature = "lzma")]
pub(crate) fn compress_lzma_blocks(src: &[u8], level: i32, max_chunk: usize) -> Option<Vec<u8>> {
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
pub(crate) fn compress(src: Vec<u8>, compression: i32) -> Result<Vec<u8>> {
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
        #[cfg(feature = "lzma")]
        2 => compress_lzma_blocks(&src, level, K_MAX_COMPRESSED_BLOCK_SIZE),
        #[cfg(feature = "lz4")]
        4 => compress_lz4_blocks(&src, level, K_MAX_COMPRESSED_BLOCK_SIZE),
        #[cfg(feature = "zstd")]
        5 => compress_zstd_blocks(&src, level, K_MAX_COMPRESSED_BLOCK_SIZE),
        _ => return Err(UnsupportedCompressionAlgorithm(alg)),
    };

    // TKey.cxx: "if (nout == 0 || nout >= fObjlen) this happens when the
    // buffer cannot be compressed" -> keep the uncompressed bytes. A block
    // that cannot fit the 24-bit size fields takes the same fallback path.
    match out {
        Some(out) if out.len() < src.len() => Ok(out),
        _ => Ok(src),
    }
}
