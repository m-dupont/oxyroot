# Compression

`oxyroot` supports reading and writing all modern ROOT compression algorithms through the [`Compression`](https://docs.rs/oxyroot/latest/oxyroot/enum.Compression.html) enum.

## Selecting Compression on Write

`RootFile::create` defaults to `Compression::Zlib(1)`. Either pass a `Compression` directly to `RootFile::create_with_compression`, or call `RootFile::set_compression` before writing trees or histograms:

```rust,no_run
use oxyroot::{Compression, RootFile};

// At file creation:
let mut file = RootFile::create_with_compression("/tmp/compressed.root", Compression::Zstd(5))?;

// Or on an already created writer:
let mut file2 = RootFile::create("/tmp/compressed2.root")?;
file2.set_compression(Compression::Lz4(4))?;
# Ok::<(), oxyroot::Error>(())
```

## Supported Settings

| `Compression` variant | ROOT `fCompress` | Notes |
|---|---|---|
| `Compression::None` | `0` (or `<= 0`) | Fastest write, largest files |
| `Compression::Zlib(level)` (`1..=9`) | `1`..=`9` / `101`..=`109` | Default is `Compression::Zlib(1)`. Uses pure-Rust `miniz_oxide`, or `zlib-ng` with feature `zlib-ng` |
| `Compression::Lzma(level)` (`1..=9`) | `201`..=`209` | Highest compression ratio, slower (`liblzma`) |
| `Compression::Lz4(level)` (`1..=9`) | `401`..=`409` | Very fast compression/decompression (`lz4`, with ROOT's 8-byte xxHash checksum prefix) |
| `Compression::Zstd(level)` (`1..=9`) | `501`..=`509` | Best speed/ratio balance (`zstd`) |

## Validation & Interoperability with ROOT `fCompress` Codes

- Levels outside `1..=9` (e.g. `Compression::Zstd(0)` or `Compression::Zstd(12)`) are rejected with `Error::Compression(CompressionError::InvalidCompressionLevel(_))` without modifying the current compression setting or creating a file on disk.
- To inspect the compression of an opened file:
  - `file.compression()` returns `Option<Compression>` (`None` if the header holds a legacy/unknown `fCompress` code).
  - `file.raw_compression()` returns the raw `i32` header `fCompress` value.
- To convert between `Compression` and numeric ROOT `fCompress` codes explicitly, use `Compression::from_root_code(code)` (or `TryFrom<i32>`) and `compression.to_root_code()`.
