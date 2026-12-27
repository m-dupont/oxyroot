use super::Error;
use super::codecs::K_MAX_COMPRESSED_BLOCK_SIZE;
#[cfg(feature = "lz4")]
use super::codecs::compress_lz4_blocks;
#[cfg(feature = "lzma")]
use super::codecs::compress_lzma_blocks;
#[cfg(feature = "zstd")]
use super::codecs::compress_zstd_blocks;
use super::codecs::{compress, compress_zlib_blocks, decompress};
use flate2::Compression;
use flate2::write::ZlibEncoder;
#[cfg(feature = "lzma")]
use liblzma::read::XzDecoder;
#[cfg(feature = "lzma")]
use std::io::Read;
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
    assert!(matches!(err, crate::rcompress::Error::Io(_)));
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
        matches!(
            err,
            crate::rcompress::Error::UnsupportedCompressionAlgorithm(3)
        ),
        "'CS' (OldCompression) must map to UnsupportedCompressionAlgorithm(3), got {err:?}"
    );

    let undefined = vec![b'X', b'X', 0, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    let mut dst = vec![0_u8; 1];
    let err = decompress(&mut dst, &undefined).unwrap_err();
    assert!(
        matches!(
            err,
            crate::rcompress::Error::UnsupportedCompressionAlgorithm(6)
        ),
        "'XX' (UndefinedCompression) must map to UnsupportedCompressionAlgorithm(6), got {err:?}"
    );
}

#[cfg(feature = "lz4")]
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
        matches!(err, crate::rcompress::Error::Io(_)),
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

#[cfg(feature = "lzma")]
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

#[cfg(feature = "lzma")]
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

#[cfg(feature = "lzma")]
#[test]
fn compress_lzma_level_zero_returns_input_verbatim() {
    let src = compressible_payload(4096);
    // level 0 -> no compression
    assert_eq!(compress(src.clone(), 200).unwrap(), src);
}

#[cfg(feature = "lzma")]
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

#[cfg(feature = "lzma")]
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
        let c =
            out[pos + 3] as usize | (out[pos + 4] as usize) << 8 | (out[pos + 5] as usize) << 16;
        let t =
            out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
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

#[cfg(feature = "lz4")]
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

#[cfg(feature = "lz4")]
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

#[cfg(feature = "lz4")]
#[test]
fn compress_lz4_level_zero_returns_input_verbatim() {
    let src = compressible_payload(4096);
    // level 0 -> no compression
    assert_eq!(compress(src.clone(), 400).unwrap(), src);
}

#[cfg(feature = "lz4")]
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

#[cfg(feature = "lz4")]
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
        let c =
            out[pos + 3] as usize | (out[pos + 4] as usize) << 8 | (out[pos + 5] as usize) << 16;
        let t =
            out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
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

#[cfg(feature = "zstd")]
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

#[cfg(feature = "zstd")]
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

#[cfg(feature = "zstd")]
#[test]
fn compress_zstd_level_zero_returns_input_verbatim() {
    let src = compressible_payload(4096);
    // level 0 -> no compression
    assert_eq!(compress(src.clone(), 500).unwrap(), src);
}

#[cfg(feature = "zstd")]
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

#[cfg(feature = "zstd")]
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
        let c =
            out[pos + 3] as usize | (out[pos + 4] as usize) << 8 | (out[pos + 5] as usize) << 16;
        let t =
            out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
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

#[cfg(all(feature = "lz4", feature = "zstd"))]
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
        let t1 =
            out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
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
        let c =
            out[pos + 3] as usize | (out[pos + 4] as usize) << 8 | (out[pos + 5] as usize) << 16;
        let t =
            out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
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
    let t1 = out[pos + 6] as usize | (out[pos + 7] as usize) << 8 | (out[pos + 8] as usize) << 16;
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
            Err(crate::rcompress::Error::InvalidCompressionLevel(_))
        ));
    }

    // Invalid ROOT codes on from_root_code
    for bad_alg in [305, 600, 601] {
        assert!(matches!(
            Compression::from_root_code(bad_alg),
            Err(crate::rcompress::Error::UnsupportedCompressionAlgorithm(_))
        ));
    }
    for bad_lvl in [10, 110, 299, 410, 599] {
        assert!(matches!(
            Compression::from_root_code(bad_lvl),
            Err(crate::rcompress::Error::InvalidCompressionLevel(_))
        ));
    }
}

#[cfg(not(all(feature = "lzma", feature = "lz4", feature = "zstd")))]
#[test]
fn disabled_codecs_return_unsupported_algorithm() {
    let payload = compressible_payload(128);
    let cases = [
        (!cfg!(feature = "lzma"), 207, [b'X', b'Z', 0]),
        (!cfg!(feature = "lz4"), 404, [b'L', b'4', 1]),
        (!cfg!(feature = "zstd"), 505, [b'Z', b'S', 1]),
    ];
    for (disabled, code, magic) in cases {
        if !disabled {
            continue;
        }
        let err = compress(payload.clone(), code).unwrap_err();
        assert!(
            matches!(err, Error::UnsupportedCompressionAlgorithm(_)),
            "compress({code}) must return UnsupportedCompressionAlgorithm, got {err:?}"
        );
        let src = vec![magic[0], magic[1], magic[2], 4, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let mut dst = vec![0u8; 1];
        let err = decompress(&mut dst, &src).unwrap_err();
        assert!(
            matches!(err, Error::UnsupportedCompressionAlgorithm(_)),
            "decompress({magic:?}) must return UnsupportedCompressionAlgorithm, got {err:?}"
        );
    }
}
