use super::common::*;
use anyhow::Result;
use std::fs;
/// One test per compression mode so a single failing algorithm is isolated.
macro_rules! compression_test {
    ($name:ident, $compression:expr) => {
        #[test]
        fn $name() -> Result<()> {
            let case = CaseDir::new(stringify!($name))?;
            fs::write(case.join("gen.C"), compression_macro($compression))?;
            run_macro(&case, "gen.C", "o.root")?;
            assert_compression_values(&case)?;
            drop(case);
            Ok(())
        }
    };
}

// ROOT compression 0: raw, uncompressed.
compression_test!(read_raw_0, 0);
// ROOT compression 101: zlib level 1.
compression_test!(read_zlib_101, 101);
// ROOT compression 404: LZ4 level 4.
compression_test!(read_lz4_404, 404);
// ROOT compression 505: ZSTD level 5.
compression_test!(read_zstd_505, 505);
// ROOT compression 207: LZMA level 7.
//
// `oxyroot` cannot *write* LZMA (`rcompress::compress` rejects algorithm 2),
// but it can *decompress* it: `rcompress::decompress` dispatches on the block
// magic `'X','Z'` to `liblzma::read::XzDecoder`, which is exactly what ROOT's
// `R__zipLZMA` produces (a raw `.lzma2` payload behind the 9-byte block header,
// see `core/lzma/src/ZipLZMA.c` in the ROOT sources).
compression_test!(read_lzma_207, 207);
