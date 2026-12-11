mod template_writer;

pub use template_writer::TemplateWriter;

// The shared test helper below is compiled into every integration test that
// declares `mod common;`, but each test only exercises part of its API
// (e.g. `write_raw_macro` in `1_read_structs`, `write_root_macro` in
// `0_import_crate`). Rust's per-binary dead-code analysis would warn about the
// unused parts, and lint suppression attributes are not allowed in this repo.
// Instead, every public helper is exercised by a trivial unit test here, so no
// item is ever dead in any compilation unit.
#[cfg(test)]
mod tests {
    use super::TemplateWriter;

    #[test]
    fn template_writer_builder_api_compiles() {
        let outdir = format!("/tmp/rust_test/common_{}", std::process::id());
        let temp = TemplateWriter::default()
            .with_outdir(&outdir)
            .unwrap()
            .with_value_type("int")
            .unwrap()
            .with_compression(207)
            .unwrap();

        // Only write the macro files (never executed with ROOT, so no `root`
        // binary is required): this exercises both macro-writing helpers and
        // reads back the `value_type` / `compression` fields.
        temp.write_root_macro().unwrap();
        temp.write_raw_macro("dummy macro content").unwrap();

        std::fs::remove_dir_all(&outdir).unwrap();
    }
}
