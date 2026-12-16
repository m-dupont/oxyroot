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

Example enabling both:

```toml
[dependencies]
oxyroot = { version = "0.1", features = ["derive", "zlib-ng"] }
```

## Installing the CLI Tools

```bash
cargo install oxyroot-ls oxyroot-dump
```

See [CLI Tools](cli.md) for usage examples.
