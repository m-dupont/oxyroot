use oxyroot::{Compression, RootFile, TreeFiller, WriteToTree, WriterTree};
use std::env;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn f64_at(i: usize) -> f64 {
    i as f64 * 0.5 + 1.25
}

fn i32_at(i: usize) -> i32 {
    ((i as i32) * 13) % 997
}

fn emit_json(engine: &str, case_name: &str, median_ms: f64, checksum: f64) {
    println!(
        "{{\"engine\":\"{engine}\",\"case\":\"{case_name}\",\"median_ms\":{median_ms:.4},\"checksum\":{checksum:.6},\"status\":\"ok\"}}"
    );
}

fn run_timed<F: FnMut() -> f64>(warmup: usize, runs: usize, mut f: F) -> (f64, f64) {
    let mut cs = 0.0;
    for _ in 0..warmup {
        cs = black_box(f());
    }
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t0 = Instant::now();
        cs = black_box(f());
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    (times[times.len() / 2], cs)
}

fn read_f64_iter(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_f64").expect("branch");
    let mut sum = 0.0f64;
    for v in branch.as_iter::<f64>().expect("iter") {
        sum += v.expect("val");
    }
    sum
}

fn read_f64_batch(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_f64").expect("branch");
    let mut sum = 0.0f64;
    for batch in branch.as_batch_iter::<f64>(4096).expect("batch iter") {
        for v in batch.expect("batch") {
            sum += v;
        }
    }
    sum
}

fn read_f64_par_batch(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_f64").expect("branch");
    let mut sum = 0.0f64;
    for batch in branch
        .as_par_batch_iter::<f64>(4096)
        .expect("par batch iter")
    {
        for v in batch.expect("batch") {
            sum += v;
        }
    }
    sum
}

fn read_vec_iter(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_vec").expect("branch");
    let mut count = 0usize;
    for v in branch.as_iter::<Vec<f64>>().expect("iter") {
        count += v.expect("val").len();
    }
    count as f64
}

fn read_vec_jagged(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_vec").expect("branch");
    let mut count = 0usize;
    for batch in branch.as_jagged_iter::<f64>(4096).expect("jagged iter") {
        count += batch.expect("batch").values.len();
    }
    count as f64
}

fn read_str_iter(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_str").expect("branch");
    let mut len = 0usize;
    for s in branch.as_iter::<String>().expect("iter") {
        len += s.expect("val").len();
    }
    len as f64
}

fn read_str_batch(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_str").expect("branch");
    let mut len = 0usize;
    for batch in branch.as_string_batch_iter(4096).expect("str batch") {
        len += batch.expect("batch").bytes.len();
    }
    len as f64
}

fn read_slice_tail(path: &Path) -> f64 {
    let mut f = RootFile::open(path).expect("open");
    let tree = f.get_tree("bench").expect("tree");
    let branch = tree.branch("v_f64").expect("branch");
    let mut sum = 0.0f64;
    for v in branch
        .as_iter_range::<f64>(999_000..1_000_000)
        .expect("range iter")
    {
        sum += v.expect("val");
    }
    sum
}

fn write_scalars(
    path: &Path,
    comp: Compression,
    basket_size: i32,
    f64s: &[f64],
    i32s: &[i32],
) -> f64 {
    let mut file = RootFile::create_with_compression(path, comp).expect("create");
    let mut tree = WriterTree::new("bench").with_basket_size(basket_size);
    tree.new_branch("v_f64", black_box(f64s.iter().copied()));
    tree.new_branch("v_i32", black_box(i32s.iter().copied()));
    tree.write(&mut file).expect("write");
    file.close().expect("close");
    f64s.len() as f64
}

#[derive(Copy, Clone, WriteToTree)]
struct Row {
    v_f64: f64,
    v_i32: i32,
}

fn write_derive(path: &Path, comp: Compression, basket_size: i32, rows: &[Row]) -> f64 {
    let mut file = RootFile::create_with_compression(path, comp).expect("create");
    let mut tree = WriterTree::new("bench").with_basket_size(basket_size);
    Row::to_tree(black_box(rows.iter().copied()), &mut tree).expect("to_tree");
    tree.write(&mut file).expect("write");
    file.close().expect("close");
    rows.len() as f64
}

fn write_filler_batch(path: &Path, comp: Compression, basket_size: i32, rows: &[Row]) -> f64 {
    let mut file = RootFile::create_with_compression(path, comp).expect("create");
    let mut filler = TreeFiller::<Row>::new_with_basket_size(&mut file, "bench", basket_size)
        .expect("new_with_basket_size");
    filler.fill_batch(black_box(rows)).expect("fill_batch");
    filler.finish().expect("finish");
    file.close().expect("close");
    rows.len() as f64
}

fn get_arg(args: &[String], name: &str, default: &str) -> String {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
        .unwrap_or_else(|| default.to_string())
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let fixtures = PathBuf::from(get_arg(&args, "--fixtures", "/tmp/oxyroot-compare/fixtures"));
    let workdir = PathBuf::from(get_arg(&args, "--workdir", "/tmp/oxyroot-compare"));
    let warmup: usize = get_arg(&args, "--warmup", "1").parse().unwrap_or(1);
    let runs: usize = get_arg(&args, "--runs", "7").parse().unwrap_or(7);

    let p_128 = fixtures.join("f64_128mb.root");
    let p_lz4 = fixtures.join("f64_32mb_lz4.root");
    let p_zstd = fixtures.join("f64_32mb_zstd.root");
    let p_cont = fixtures.join("containers.root");
    let p_slice = fixtures.join("slice_1m.root");

    // 1T as_iter
    for (case, path) in [
        ("read_f64_128mb", &p_128),
        ("read_f64_32mb_lz4", &p_lz4),
        ("read_f64_32mb_zstd", &p_zstd),
    ] {
        let (ms, cs) = run_timed(warmup, runs, || read_f64_iter(path));
        emit_json("oxyroot as_iter", case, ms, cs);
    }
    let (ms, cs) = run_timed(warmup, runs, || read_vec_iter(&p_cont));
    emit_json("oxyroot as_iter", "read_vec_f64", ms, cs);
    let (ms, cs) = run_timed(warmup, runs, || read_str_iter(&p_cont));
    emit_json("oxyroot as_iter", "read_string", ms, cs);

    // 1T batch / jagged / string_batch / as_iter_range
    for (case, path) in [
        ("read_f64_128mb", &p_128),
        ("read_f64_32mb_lz4", &p_lz4),
        ("read_f64_32mb_zstd", &p_zstd),
    ] {
        let (ms, cs) = run_timed(warmup, runs, || read_f64_batch(path));
        emit_json("oxyroot batch/jagged", case, ms, cs);
    }
    let (ms, cs) = run_timed(warmup, runs, || read_vec_jagged(&p_cont));
    emit_json("oxyroot batch/jagged", "read_vec_f64", ms, cs);
    let (ms, cs) = run_timed(warmup, runs, || read_str_batch(&p_cont));
    emit_json("oxyroot batch/jagged", "read_string", ms, cs);
    let (ms, cs) = run_timed(warmup, runs, || read_slice_tail(&p_slice));
    emit_json("oxyroot as_iter_range", "read_slice_tail", ms, cs);

    // 4T parallel batch
    for (case, path) in [
        ("read_f64_128mb_4t", &p_128),
        ("read_f64_32mb_lz4_4t", &p_lz4),
        ("read_f64_32mb_zstd_4t", &p_zstd),
    ] {
        let (ms, cs) = run_timed(warmup, runs, || read_f64_par_batch(path));
        emit_json("oxyroot par_batch (4T)", case, ms, cs);
    }

    // Write (500k f64 + i32)
    let n_write = 500_000usize;
    let f64s: Vec<f64> = (0..n_write).map(f64_at).collect();
    let i32s: Vec<i32> = (0..n_write).map(i32_at).collect();
    let rows: Vec<Row> = (0..n_write)
        .map(|i| Row {
            v_f64: f64_at(i),
            v_i32: i32_at(i),
        })
        .collect();

    for (case, comp) in [
        ("write_scalars_none", Compression::None),
        ("write_scalars_lz4", Compression::Lz4(4)),
        ("write_scalars_zstd", Compression::Zstd(5)),
    ] {
        let out_32k = workdir.join(format!("out_oxyroot_32k_{case}.root"));
        let (ms, cs) =
            run_timed(warmup, runs, || write_scalars(&out_32k, comp, 32 * 1024, &f64s, &i32s));
        let _ = std::fs::remove_file(&out_32k);
        emit_json("oxyroot new_branch (32KiB)", case, ms, cs);

        let out_256k = workdir.join(format!("out_oxyroot_256k_{case}.root"));
        let (ms, cs) = run_timed(warmup, runs, || {
            write_scalars(&out_256k, comp, 256 * 1024, &f64s, &i32s)
        });
        let _ = std::fs::remove_file(&out_256k);
        emit_json("oxyroot new_branch (256KiB)", case, ms, cs);

        let out_derive_32k = workdir.join(format!("out_oxyroot_derive_32k_{case}.root"));
        let (ms, cs) = run_timed(warmup, runs, || {
            write_derive(&out_derive_32k, comp, 32 * 1024, &rows)
        });
        let _ = std::fs::remove_file(&out_derive_32k);
        emit_json("oxyroot WriteToTree (32KiB)", case, ms, cs);

        let out_derive = workdir.join(format!("out_oxyroot_derive_256k_{case}.root"));
        let (ms, cs) = run_timed(warmup, runs, || {
            write_derive(&out_derive, comp, 256 * 1024, &rows)
        });
        let _ = std::fs::remove_file(&out_derive);
        emit_json("oxyroot WriteToTree (256KiB)", case, ms, cs);

        let out_filler = workdir.join(format!("out_oxyroot_filler_32k_{case}.root"));
        let (ms, cs) = run_timed(warmup, runs, || {
            write_filler_batch(&out_filler, comp, 32 * 1024, &rows)
        });
        let _ = std::fs::remove_file(&out_filler);
        emit_json("oxyroot TreeFiller (32KiB)", case, ms, cs);
    }
}
