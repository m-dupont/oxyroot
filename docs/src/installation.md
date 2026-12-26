# Installation & Features

Add `oxyroot` to your `Cargo.toml`:

```toml
[dependencies]
oxyroot = "0.1"
```

## Optional Cargo Features

| Feature | Default | Description |
|---|---|---|
| `derive` | Off | Enables `#[derive(ReadFromTree, WriteToTree, Marshaler)]` from `oxyroot_derive` |
| `zlib-ng` | Off | Switches `flate2` from pure-Rust `miniz_oxide` to the `zlib-ng` C backend for faster zlib compression/decompression |
| `parallel` | Off | Enables intra-branch parallel basket reading/decoding via `rayon` (`as_par_iter`, `as_par_iter_range`, `as_par_batch_iter`, `par_collect`) |

Example enabling all three:

```toml
[dependencies]
oxyroot = { version = "0.1", features = ["derive", "zlib-ng", "parallel"] }
```

## Installing the CLI Tools

```bash
cargo install oxyroot-ls oxyroot-dump
```

See [CLI Tools](cli.md) for usage examples.
