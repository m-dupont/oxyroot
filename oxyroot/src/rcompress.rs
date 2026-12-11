use flate2::read::ZlibDecoder;
use lz4::block::decompress_to_buffer as LZ4_decompress_to_buffer;
use std::io::Read;
use xz2::read::XzDecoder;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "IO error in rcompress: {}", e),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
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
#[allow(dead_code)]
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
        let srcsz = HEADER_SIZE
            + (hdr[3] as usize | (hdr[4] as usize) << 8 | (hdr[5] as usize) << 16);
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

pub fn compress(src: Vec<u8>, compression: i32) -> Result<Vec<u8>> {
    assert_eq!(compression, 1);

    let (kind, level) = root_compress_algo_level(compression);

    if kind == Kind::UseGlobal || level == 0 || src.len() < 512 {
        // no compression
        // let mut dst = Vec::new();
        //std::io::copy(src, &mut dst)?;
        return Ok(src);
    }

    unimplemented!();

    // let mut dst = Vec::new();
    // {
    //     let mut w = flate2::write::ZlibEncoder::new(&mut dst, flate2::Compression::default());
    //     std::io::copy(&mut src, &mut w)?;
    // }
    //
    // Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::decompress;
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
}
