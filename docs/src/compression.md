# Compression

`oxyroot` supports reading and writing all modern ROOT compression algorithms using ROOT's `fCompress` integer convention (`algorithm * 100 + level`, where `level` is `1..=9`).

## Selecting Compression on Write

`RootFile::create` defaults to `1` (ROOT legacy zlib, level 1). Call `RootFile::set_compression` before writing trees or histograms:

```rust
use oxyroot::RootFile;

let mut file = RootFile::create("/tmp/compressed.root")?;
file.set_compression(505)?; // ZSTD, level 5
```

## Supported Settings

| `fCompress` | Algorithm | Notes |
|---|---|---|
| `<= 0` (e.g. `0`) | Uncompressed | Fastest write, largest files |
| `1`..=`9` | Zlib (legacy algorithm `0`) | Default is `1` |
| `101`..=`109` | Zlib (explicit algorithm `1`) | Pure-Rust `miniz_oxide` by default, or `zlib-ng` with feature `zlib-ng` |
| `201`..=`209` | LZMA (`xz2`) | Highest compression ratio, slower |
| `401`..=`409` | LZ4 (`lz4`) | Very fast compression/decompression (includes ROOT's 8-byte xxHash checksum prefix) |
| `501`..=`509` | ZSTD (`zstd`) | Best speed/ratio balance |

Invalid algorithms (such as `3xx` OldCompression or `>= 600` with a non-zero level) are rejected with an error without modifying the current compression setting.
