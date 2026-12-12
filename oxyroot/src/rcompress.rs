use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use lz4::block::decompress_to_buffer as LZ4_decompress_to_buffer;
use std::io::{Read, Write};
use xz2::read::XzDecoder;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// The requested compression algorithm is not supported on write.
    UnsupportedCompressionAlgorithm(i32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "IO error in rcompress: {}", e),
            Error::UnsupportedCompressionAlgorithm(alg) => {
                write!(
                    f,
                    "rcompress: compression algorithm {} is not supported on write",
                    alg
                )
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::UnsupportedCompressionAlgorithm(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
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
            Kind::Inherit => {
                unimplemented!()
            }
            Kind::UseGlobal => {
                unimplemented!()
            }

            Kind::Zlib => {
                let mut d = ZlibDecoder::new(payload);
                d.read_exact(block_dst)?;
            }
            Kind::Lzma => {
                let mut d = XzDecoder::new(payload);
                d.read_exact(block_dst)?;
            }
            Kind::OldCompression => {
                unimplemented!()
            }
            Kind::LZ4 => {
                // LZ4 blocks carry an 8-byte XXH64 checksum right after the
                // 9-byte header (ZipLZ4.cxx kChecksumOffset = 9): the payload
                // to decompress starts 8 bytes into the block payload.
                LZ4_decompress_to_buffer(&payload[8..], Some(tgtsz as i32), block_dst)?;
            }
            Kind::Zstd => {
                unimplemented!()
            }
            Kind::UndefinedCompression => {
                unimplemented!()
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

/// Write the 9-byte ROOT zlib block header (see `R__zipZLIB`,
/// core/zip/src/RZip.cxx): 'Z', 'L', Z_DEFLATED (8), then the compressed
/// payload size and the uncompressed chunk size as 24-bit little-endian.
fn write_zlib_header(block: &mut Vec<u8>, compressed_len: usize, uncompressed_len: usize) {
    let c = compressed_len as u32;
    let t = uncompressed_len as u32;
    block.push(b'Z');
    block.push(b'L');
    block.push(8);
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
            let mut e = ZlibEncoder::new(&mut payload, Compression::new(level));
            e.write_all(chunk).ok()?;
            e.finish().ok()?;
        }
        if payload.len() > K_MAX_COMPRESSED_BLOCK_SIZE || chunk.len() > K_MAX_COMPRESSED_BLOCK_SIZE
        {
            return None;
        }
        write_zlib_header(&mut out, payload.len(), chunk.len());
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
/// zlib, e.g. the `1` written by `RootFile::create`) and `alg == 1` (explicit
/// zlib, `101..=109`) both select Zlib. Any other algorithm with `level > 0`
/// returns [`Error::UnsupportedCompressionAlgorithm`].
///
/// Returns the input verbatim (uncompressed) when `compression <= 0`, when
/// `level == 0`, or when compression does not reduce the size (the
/// `nout >= fObjlen` fallback of `TKey::Write`).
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

    if alg != 0 && alg != 1 {
        return Err(Error::UnsupportedCompressionAlgorithm(alg));
    }

    let out = compress_zlib_blocks(&src, level as u32, K_MAX_COMPRESSED_BLOCK_SIZE)
        .ok_or(Error::UnsupportedCompressionAlgorithm(alg))?;

    // TKey.cxx: "if (nout == 0 || nout >= fObjlen) this happens when the
    // buffer cannot be compressed" -> keep the uncompressed bytes.
    if out.len() >= src.len() {
        return Ok(src);
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{compress, compress_zlib_blocks, decompress, Error, K_MAX_COMPRESSED_BLOCK_SIZE};
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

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
        // alg 2 = LZMA, 4 = LZ4, 5 = ZSTD: not supported on write
        for compression in [201, 401, 501, 207] {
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
}
