# Installation & Features

Add `oxyroot` to your `Cargo.toml`:

```toml
[dependencies]
oxyroot = "0.3"
```

## Cargo Features

| Feature | Default | Description |
|---|---|---|
| `lzma` | On | Enables LZMA compression/decompression via `liblzma` |
| `lz4` | On | Enables LZ4 compression/decompression via `lz4` + `xxhash-rust` |
| `zstd` | On | Enables Zstandard compression/decompression via `zstd` |
| `derive` | Off | Enables `#[derive(ReadFromTree, WriteToTree, Marshaler)]` from `oxyroot_derive` |
| `zlib-ng` | Off | Switches `flate2` from pure-Rust `miniz_oxide` to the `zlib-ng` C backend for faster zlib compression/decompression |
| `parallel` | Off | Enables intra-branch parallel basket reading/decoding via `rayon` (`as_par_iter`, `as_par_iter_range`, `as_par_batch_iter`, `par_collect`) |

Example enabling the optional features:

```toml
[dependencies]
oxyroot = { version = "0.3", features = ["derive", "zlib-ng", "parallel"] }
```

### Pure-Rust Build (No C Dependencies)

Disable default features to compile without any C toolchain (supports uncompressed and zlib-compressed `.root` files via pure-Rust `miniz_oxide`):

```toml
[dependencies]
oxyroot = { version = "0.3", default-features = false }
```

## Installing the CLI Tools

```bash
cargo install oxyroot-ls oxyroot-dump
```

See [CLI Tools](cli.md) for usage examples.
