fn main() {
    // Declare the custom `doc_cfg` cfg used by the docs.rs metadata in Cargo.toml
    // (rustdoc-args = ["--cfg", "doc_cfg"]) so that `cargo check` does not warn
    // about an unexpected cfg condition.
    println!("cargo::rustc-check-cfg=cfg(doc_cfg)");
}