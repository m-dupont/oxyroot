use oxyroot::{Compression, DynamicTreeFiller, RootFile};

fn run_big_file_roundtrip(target_bytes: u64, tag: &str) {
    let path =
        std::env::temp_dir().join(format!("oxyroot_bigfile_{tag}_{}.root", std::process::id()));
    let _ = std::fs::remove_file(&path);

    let chunk = "x".repeat(1024);
    // Each row writes 8 bytes (f64) + ~1025 bytes (String) ~= 1033 bytes uncompressed.
    let n_rows: usize = (target_bytes / 1024) as usize;
    let mut expected_sum = 0.0_f64;

    {
        let mut file = RootFile::create_with_compression(&path, Compression::None).expect("create");

        let mut filler = DynamicTreeFiller::new(&mut file, "events")
            .expect("filler")
            .with_basket_size(256 * 1024);
        let c_x = filler.add_column::<f64>("x").expect("col x");
        let c_s = filler.add_column::<String>("s").expect("col s");

        for i in 0..n_rows {
            let x = i as f64;
            expected_sum += x;
            filler.push(c_x, &x).expect("push x");
            filler.push(c_s, &chunk).expect("push s");
            filler.end_row().expect("end_row");
        }
        filler.finish().expect("finish filler");
        file.finish().expect("finish file");
    }

    let size = std::fs::metadata(&path).expect("metadata").len();
    assert!(
        size > target_bytes,
        "expected file size > {target_bytes}, got {size}"
    );

    let mut reader = RootFile::open(&path).expect("reopen big file");
    let tree = reader.get_tree("events").expect("events tree");
    assert_eq!(tree.entries(), n_rows as i64);

    let mut got_sum = 0.0_f64;
    for batch in tree
        .branch("x")
        .expect("x")
        .as_batch_iter::<f64>(4096)
        .expect("batch")
    {
        got_sum += batch.expect("batch ok").into_iter().sum::<f64>();
    }
    assert_eq!(got_sum, expected_sum);

    // Spot-check start, middle (around 2 GiB), and end String entries.
    for idx in [0_u64, (n_rows as u64) / 2, (n_rows as u64) - 1] {
        let s: String = tree
            .branch("s")
            .expect("s")
            .as_iter_range::<String>(idx..idx + 1)
            .expect("range")
            .next()
            .expect("entry")
            .expect("ok");
        assert_eq!(s.len(), chunk.len());
    }
    drop(tree);
    drop(reader);

    let _ = std::fs::remove_file(&path);
}

#[test]
#[ignore = "writes > 2.1 GiB temporary file; run explicitly with --ignored"]
fn write_and_read_over_2gb() {
    run_big_file_roundtrip(2_150_000_000, "2gb");
}

#[test]
#[ignore = "writes > 4.1 GiB temporary file; run explicitly with --ignored"]
fn write_and_read_over_4gb() {
    run_big_file_roundtrip(4_200_000_000, "4gb");
}
