//! Criterion benchmarks for writing `.root` files with `oxyroot`.
//!
//! One benchmark group (`write_tree`) covering scalar serialization
//! (`f64` + `i32`) under no compression, LZ4, ZSTD, and Zlib, `Vec<f64>` and
//! `String` container serialization without compression, and (with the `derive`
//! feature) a `#[derive(WriteToTree)]` struct matching `scalars_uncompressed`.
//!
//! Deterministic input vectors are pre-allocated once per benchmark group
//! (outside the timed `b.iter(...)` closures) and written to a temporary file
//! removed automatically by an RAII guard.

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Duration;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use oxyroot::{Compression, RootFile, WriterTree};

/// Number of scalar entries written per iteration.
const N: usize = 100_000;

/// Number of `Vec<f64>` entries written per iteration.
const N_VEC: usize = 25_000;

/// RAII guard that removes a temporary `.root` file on drop.
struct TempRootFile(PathBuf);

impl TempRootFile {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!(
            "oxyroot_bench_{}_{}_{}.root",
            std::process::id(),
            std::thread::current().name().unwrap_or("main"),
            name,
        )))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRootFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Deterministic `f64` value for entry `i`.
fn f64_at(i: usize) -> f64 {
    i as f64 * 0.5 + 1.25
}

/// Deterministic `i32` value for entry `i`.
fn i32_at(i: usize) -> i32 {
    (i as i32 * 13) % 997
}

/// Deterministic `Vec<f64>` value for entry `i` (4 elements per entry).
fn vec_f64_at(i: usize) -> Vec<f64> {
    (0..4).map(|j| f64_at(i + j)).collect()
}

/// Deterministic `String` value for entry `i`.
fn string_at(i: usize) -> String {
    format!("row_{i}")
}

/// Criterion defaults for the write benchmarks.
///
/// Set at the [`Criterion`] level rather than per `BenchmarkGroup` so that the
/// `--warm-up-time`, `--measurement-time` and `--sample-size` CLI flags keep
/// overriding them (a group-level setter would hard-shadow the flag).
fn write_criterion_config() -> Criterion {
    Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3))
        .sample_size(20)
}

/// Benchmark group: writing a `TTree` with scalar and container branches.
fn bench_write_tree(c: &mut Criterion) {
    let mut group = c.benchmark_group("write_tree");

    // Pre-allocate deterministic inputs once, outside the timed closures.
    let scalars_f64: Vec<f64> = (0..N).map(f64_at).collect();
    let scalars_i32: Vec<i32> = (0..N).map(i32_at).collect();
    let vecs: Vec<Vec<f64>> = (0..N_VEC).map(vec_f64_at).collect();
    let strings: Vec<String> = (0..N_VEC).map(string_at).collect();

    let temp = TempRootFile::new("write");

    // Scalar branches (f64 + i32), uncompressed.
    group.throughput(Throughput::Elements(N as u64));
    group.bench_function("scalars_uncompressed", |b| {
        b.iter(|| {
            let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
                .expect("create write fixture");
            let mut tree = WriterTree::new("bench");
            tree.new_branch("v_f64", black_box(scalars_f64.iter().copied()));
            tree.new_branch("v_i32", black_box(scalars_i32.iter().copied()));
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        });
    });

    // Scalar branches (f64 + i32), LZ4.
    group.bench_function("scalars_lz4", |b| {
        b.iter(|| {
            let mut file = RootFile::create_with_compression(temp.path(), Compression::Lz4(4))
                .expect("create lz4 fixture");
            let mut tree = WriterTree::new("bench");
            tree.new_branch("v_f64", black_box(scalars_f64.iter().copied()));
            tree.new_branch("v_i32", black_box(scalars_i32.iter().copied()));
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        });
    });

    // Scalar branches (f64 + i32), ZSTD.
    group.bench_function("scalars_zstd", |b| {
        b.iter(|| {
            let mut file = RootFile::create_with_compression(temp.path(), Compression::Zstd(5))
                .expect("create zstd fixture");
            let mut tree = WriterTree::new("bench");
            tree.new_branch("v_f64", black_box(scalars_f64.iter().copied()));
            tree.new_branch("v_i32", black_box(scalars_i32.iter().copied()));
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        });
    });

    // Scalar branches (f64 + i32), Zlib.
    group.bench_function("scalars_zlib", |b| {
        b.iter(|| {
            let mut file = RootFile::create_with_compression(temp.path(), Compression::Zlib(1))
                .expect("create zlib fixture");
            let mut tree = WriterTree::new("bench");
            tree.new_branch("v_f64", black_box(scalars_f64.iter().copied()));
            tree.new_branch("v_i32", black_box(scalars_i32.iter().copied()));
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        });
    });

    // Container branch (Vec<f64>), uncompressed.
    group.throughput(Throughput::Elements(N_VEC as u64));
    group.bench_function("vec_f64_uncompressed", |b| {
        b.iter(|| {
            let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
                .expect("create vec fixture");
            let mut tree = WriterTree::new("bench");
            tree.new_branch("v_vec", black_box(vecs.iter().cloned()));
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        });
    });

    // Container branch (String), uncompressed.
    group.bench_function("string_uncompressed", |b| {
        b.iter(|| {
            let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
                .expect("create string fixture");
            let mut tree = WriterTree::new("bench");
            tree.new_branch("v_str", black_box(strings.iter().cloned()));
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        });
    });

    #[cfg(feature = "derive")]
    {
        use oxyroot::WriteToTree;

        #[derive(Copy, Clone, WriteToTree)]
        struct Row {
            v_f64: f64,
            v_i32: i32,
        }

        let rows: Vec<Row> = (0..N)
            .map(|i| Row {
                v_f64: f64_at(i),
                v_i32: i32_at(i),
            })
            .collect();

        group.throughput(Throughput::Elements(N as u64));
        group.bench_function("derive_write_to_tree", |b| {
            b.iter(|| {
                let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
                    .expect("create derive write fixture");
                let mut tree = WriterTree::new("bench");
                Row::to_tree(black_box(rows.iter().copied()), &mut tree).expect("to_tree");
                tree.write(&mut file).expect("write");
                file.close().expect("close");
            });
        });

        group.bench_function("filler_fill", |b| {
            b.iter(|| {
                let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
                    .expect("create filler write fixture");
                let mut filler = oxyroot::TreeFiller::<Row>::new(&mut file, "bench")
                    .expect("create TreeFiller");
                for row in black_box(&rows) {
                    filler.fill(row).expect("fill");
                }
                filler.finish().expect("finish");
                file.close().expect("close");
            });
        });

        group.bench_function("filler_batch", |b| {
            b.iter(|| {
                let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
                    .expect("create filler batch fixture");
                let mut filler = oxyroot::TreeFiller::<Row>::new(&mut file, "bench")
                    .expect("create TreeFiller");
                filler.fill_batch(black_box(&rows)).expect("fill_batch");
                filler.finish().expect("finish");
                file.close().expect("close");
            });
        });
    }

    drop(temp);
    group.finish();
}

criterion_group! {
    name = benches;
    config = write_criterion_config();
    targets = bench_write_tree
}
criterion_main!(benches);
