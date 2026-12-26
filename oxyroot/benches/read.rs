//! Criterion benchmarks for reading `.root` files written by `oxyroot`.
//!
//! Five benchmark groups:
//! - `read_primitives`: opening a small file and iterating a scalar branch.
//! - `read_compression`: reading a large `f64` branch under various compression settings.
//! - `read_containers_and_derive`: reading `Vec<f64>`, `[f64; 4]`, `String`, and (with
//!   the `derive` feature) a `#[derive(ReadFromTree)]` struct.
//! - `read_parallel`: concurrent branch reads across 1/2/4 threads via `std::thread::scope`.
//! - `read_large`: out-of-L3 uncompressed read (128 MB), heavy single-branch ZSTD read,
//!   and tail-slicing via `.skip()`.
//!
//! Fixtures are generated once per benchmark group into temporary files under
//! `std::env::temp_dir()` and removed automatically by an RAII guard.

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Duration;

use criterion::{
    BenchmarkId, Criterion, SamplingMode, Throughput, criterion_group, criterion_main,
};
use oxyroot::{Compression, ReaderTree, RootFile, WriterTree};

/// Number of entries written for the primitives, compression and parallel fixtures.
const N: usize = 200_000;

/// Number of entries written for the containers & derive fixture.
const N_CONTAINERS: usize = 50_000;

/// Number of entries written per branch in the parallel fixture.
///
/// Dedicated (and larger than [`N`]) so that the strong-scaling measurement has a
/// per-branch workload big enough for thread-count scaling to be visible: every
/// `threads` setting reads all four branches, i.e. `4 * PARALLEL_N` elements.
const PARALLEL_N: usize = 1_000_000;

/// Number of `f64` entries for the out-of-L3 large read fixture (16M * 8 B = 128 MB).
const LARGE_N: usize = 16_000_000;

/// Number of `f64` entries for the heavy single-branch ZSTD fixture (4M * 8 B = 32 MB raw).
const SINGLE_BRANCH_N: usize = 4_000_000;

/// Number of `f64` entries for the tail-slicing baseline fixture.
const SLICE_N: usize = 1_000_000;

/// Number of entries skipped in the tail-slicing baseline (reads the final 1,000 entries).
const SLICE_SKIP: usize = 999_000;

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

/// Deterministic `String` value for entry `i`.
fn string_at(i: usize) -> String {
    format!("row_{i}")
}

/// Deterministic `Vec<f64>` value for entry `i` (4 elements per entry).
fn vec_f64_at(i: usize) -> Vec<f64> {
    (0..4).map(|j| f64_at(i + j)).collect()
}

/// Deterministic `[f64; 4]` value for entry `i`.
fn array_f64_at(i: usize) -> [f64; 4] {
    [f64_at(i), f64_at(i + 1), f64_at(i + 2), f64_at(i + 3)]
}

/// Write a 200,000-entry tree with an `f64` branch and an `i32` branch.
///
/// Returns the temporary file (removed on drop) and its in-memory bytes.
fn setup_primitives(name: &str) -> (TempRootFile, Vec<u8>) {
    let temp = TempRootFile::new(name);
    {
        let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
            .expect("create primitive fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("v_f64", (0..N).map(f64_at));
        tree.new_branch("v_i32", (0..N).map(i32_at));
        tree.write(&mut file).expect("write primitive fixture");
        file.close().expect("close primitive fixture");
    }
    let bytes = std::fs::read(temp.path()).expect("read primitive fixture bytes");
    (temp, bytes)
}

/// Write a 200,000-entry tree with an `f64` branch using the given compression.
fn setup_compression(name: &str, compression: Compression) -> (TempRootFile, Vec<u8>) {
    let temp = TempRootFile::new(name);
    {
        let mut file = RootFile::create_with_compression(temp.path(), compression)
            .expect("create compression fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("v_f64", (0..N).map(f64_at));
        tree.write(&mut file).expect("write compression fixture");
        file.close().expect("close compression fixture");
    }
    let bytes = std::fs::read(temp.path()).expect("read compression fixture bytes");
    (temp, bytes)
}

/// Write a `N_CONTAINERS`-entry tree with `f64`, `i32`, `Vec<f64>`, `[f64; 4]`, and `String` branches.
fn setup_containers() -> TempRootFile {
    let temp = TempRootFile::new("containers");
    {
        let mut file = RootFile::create(temp.path()).expect("create containers fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("v_f64", (0..N_CONTAINERS).map(f64_at));
        tree.new_branch("v_i32", (0..N_CONTAINERS).map(i32_at));
        tree.new_branch("v_vec", (0..N_CONTAINERS).map(vec_f64_at));
        tree.new_branch("v_arr", (0..N_CONTAINERS).map(array_f64_at));
        tree.new_branch("v_str", (0..N_CONTAINERS).map(string_at));
        tree.write(&mut file).expect("write containers fixture");
        file.close().expect("close containers fixture");
    }
    temp
}

/// Write a [`PARALLEL_N`]-entry tree with four `f64` branches (`b0..b3`), compressed
/// with LZ4 so per-thread CPU decompression work scales visibly.
fn setup_parallel() -> TempRootFile {
    let temp = TempRootFile::new("parallel");
    {
        let mut file = RootFile::create_with_compression(temp.path(), Compression::Lz4(4))
            .expect("create parallel fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("b0", (0..PARALLEL_N).map(f64_at));
        tree.new_branch("b1", (0..PARALLEL_N).map(|i| f64_at(i + 1)));
        tree.new_branch("b2", (0..PARALLEL_N).map(|i| f64_at(i + 2)));
        tree.new_branch("b3", (0..PARALLEL_N).map(|i| f64_at(i + 3)));
        tree.write(&mut file).expect("write parallel fixture");
        file.close().expect("close parallel fixture");
    }
    temp
}

/// Write a [`LARGE_N`]-entry uncompressed `f64` tree (128 MB raw) exceeding typical L3 caches.
fn setup_large_uncompressed() -> TempRootFile {
    let temp = TempRootFile::new("large_uncompressed");
    {
        let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
            .expect("create large uncompressed fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("v_f64", (0..LARGE_N).map(f64_at));
        tree.write(&mut file)
            .expect("write large uncompressed fixture");
        file.close().expect("close large uncompressed fixture");
    }
    temp
}

/// Write a [`SINGLE_BRANCH_N`]-entry `f64` tree compressed with ZSTD (level 5).
fn setup_single_branch_zstd() -> TempRootFile {
    let temp = TempRootFile::new("single_branch_zstd");
    {
        let mut file = RootFile::create_with_compression(temp.path(), Compression::Zstd(5))
            .expect("create single-branch zstd fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("v_f64", (0..SINGLE_BRANCH_N).map(f64_at));
        tree.write(&mut file)
            .expect("write single-branch zstd fixture");
        file.close().expect("close single-branch zstd fixture");
    }
    temp
}

/// Write a [`SLICE_N`]-entry uncompressed `f64` tree for tail-slicing measurements.
fn setup_slice_fixture() -> TempRootFile {
    let temp = TempRootFile::new("slice_fixture");
    {
        let mut file = RootFile::create_with_compression(temp.path(), Compression::None)
            .expect("create slice fixture");
        let mut tree = WriterTree::new("bench");
        tree.new_branch("v_f64", (0..SLICE_N).map(f64_at));
        tree.write(&mut file).expect("write slice fixture");
        file.close().expect("close slice fixture");
    }
    temp
}

/// Criterion defaults for the read benchmarks.
///
/// Set at the [`Criterion`] level rather than per `BenchmarkGroup` so that the
/// `--warm-up-time`, `--measurement-time` and `--sample-size` CLI flags keep
/// overriding them (a group-level setter would hard-shadow the flag).
fn read_criterion_config() -> Criterion {
    Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(6))
        .sample_size(50)
}

/// Benchmark group: opening a file and reading scalar branches.
fn bench_read_primitives(c: &mut Criterion) {
    let mut group = c.benchmark_group("read_primitives");
    group.throughput(Throughput::Elements(N as u64));

    let (temp, bytes) = setup_primitives("primitives");

    let mut file = RootFile::open(temp.path()).expect("open primitives fixture");
    let tree = file.get_tree("bench").expect("get primitives tree");

    // Pre-warm page cache and reader state before the first timed benchmark
    // so `open_f64` does not absorb one-time setup variance right after fixture creation.
    {
        let warmup_branch = tree.branch("v_f64").expect("warmup branch v_f64");
        let warmup_sum = warmup_branch
            .as_iter::<f64>()
            .expect("warmup iter f64")
            .map(|v| v.expect("warmup value"))
            .fold(0.0f64, |acc, v| acc + black_box(v));
        black_box(warmup_sum);
    }

    group.bench_function("open_f64", |b| {
        b.iter(|| {
            let branch = tree.branch("v_f64").expect("branch v_f64");
            let iter = branch.as_iter::<f64>().expect("iter f64");
            let sum = iter
                .map(|v| v.expect("value"))
                .fold(0.0f64, |acc, v| acc + black_box(v));
            black_box(sum)
        });
    });

    group.bench_function("batch_f64", |b| {
        b.iter(|| {
            let branch = tree.branch("v_f64").expect("branch v_f64");
            let iter = branch.as_batch_iter::<f64>(4096).expect("batch iter f64");
            let mut sum = 0.0f64;
            for batch in iter {
                for v in batch.expect("batch") {
                    sum += black_box(v);
                }
            }
            black_box(sum)
        });
    });

    let mut from_bytes_file =
        RootFile::from_bytes(black_box(bytes.clone())).expect("from_bytes primitives");
    let from_bytes_tree = from_bytes_file
        .get_tree("bench")
        .expect("get from_bytes tree");
    group.bench_function("from_bytes_f64", |b| {
        b.iter(|| {
            let branch = from_bytes_tree.branch("v_f64").expect("branch v_f64");
            let iter = branch.as_iter::<f64>().expect("iter f64");
            let sum = iter
                .map(|v| v.expect("value"))
                .fold(0.0f64, |acc, v| acc + black_box(v));
            black_box(sum)
        });
    });

    group.bench_function("open_i32", |b| {
        b.iter(|| {
            let branch = tree.branch("v_i32").expect("branch v_i32");
            let iter = branch.as_iter::<i32>().expect("iter i32");
            let sum = iter
                .map(|v| v.expect("value"))
                .fold(0i64, |acc, v| acc + black_box(v) as i64);
            black_box(sum)
        });
    });

    let mut from_bytes_file_i32 = RootFile::from_bytes(black_box(bytes)).expect("from_bytes i32");
    let from_bytes_tree_i32 = from_bytes_file_i32
        .get_tree("bench")
        .expect("get from_bytes i32 tree");
    group.bench_function("from_bytes_i32", |b| {
        b.iter(|| {
            let branch = from_bytes_tree_i32.branch("v_i32").expect("branch v_i32");
            let iter = branch.as_iter::<i32>().expect("iter i32");
            let sum = iter
                .map(|v| v.expect("value"))
                .fold(0i64, |acc, v| acc + black_box(v) as i64);
            black_box(sum)
        });
    });

    drop(file);
    drop(from_bytes_file);
    drop(from_bytes_file_i32);
    drop(temp);
    group.finish();
}

/// Benchmark group: reading a large `f64` branch under different compressions.
fn bench_read_compression(c: &mut Criterion) {
    let mut group = c.benchmark_group("read_compression");
    group.throughput(Throughput::Elements(N as u64));

    let codecs = [
        ("none", Compression::None),
        ("zlib", Compression::Zlib(1)),
        ("lz4", Compression::Lz4(4)),
        ("zstd", Compression::Zstd(5)),
    ];

    let mut fixtures: Vec<(TempRootFile, RootFile, ReaderTree)> = Vec::new();

    for (codec_name, compression) in codecs {
        let (temp, _bytes) = setup_compression(codec_name, compression);
        let mut file = RootFile::open(temp.path()).expect("open compression fixture");
        let tree = file.get_tree("bench").expect("get compression tree");

        group.bench_function(BenchmarkId::new("read", codec_name), |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch.as_iter::<f64>().expect("iter f64");
                let sum = iter
                    .map(|v| v.expect("value"))
                    .fold(0.0f64, |acc, v| acc + black_box(v));
                black_box(sum)
            });
        });

        fixtures.push((temp, file, tree));
    }

    for (temp, file, tree) in fixtures {
        drop(tree);
        drop(file);
        drop(temp);
    }
    group.finish();
}

/// Benchmark group: reading container branches and a derived struct.
fn bench_read_containers_and_derive(c: &mut Criterion) {
    let mut group = c.benchmark_group("read_containers_and_derive");
    group.throughput(Throughput::Elements(N_CONTAINERS as u64));

    let temp = setup_containers();
    let mut file = RootFile::open(temp.path()).expect("open containers fixture");
    let tree = file.get_tree("bench").expect("get containers tree");

    group.bench_function("vec_f64", |b| {
        b.iter(|| {
            let branch = tree.branch("v_vec").expect("branch v_vec");
            let iter = branch.as_iter::<Vec<f64>>().expect("iter Vec<f64>");
            let count = iter.map(|v| v.expect("value").len()).sum::<usize>();
            black_box(count)
        });
    });

    group.bench_function("jagged_vec_f64", |b| {
        b.iter(|| {
            let branch = tree.branch("v_vec").expect("branch v_vec");
            let iter = branch.as_jagged_iter::<f64>(4096).expect("jagged iter f64");
            let count = iter
                .map(|batch| {
                    let b = batch.expect("jagged batch");
                    b.values.len()
                })
                .sum::<usize>();
            black_box(count)
        });
    });

    group.bench_function("array_f64_4", |b| {
        b.iter(|| {
            let branch = tree.branch("v_arr").expect("branch v_arr");
            let iter = branch.as_iter::<[f64; 4]>().expect("iter [f64; 4]");
            let sum = iter
                .map(|v| {
                    let a = v.expect("value");
                    a[0] + a[1] + a[2] + a[3]
                })
                .fold(0.0f64, |acc, v| acc + black_box(v));
            black_box(sum)
        });
    });

    group.bench_function("string", |b| {
        b.iter(|| {
            let branch = tree.branch("v_str").expect("branch v_str");
            let iter = branch.as_iter::<String>().expect("iter String");
            let len = iter.map(|s| s.expect("value").len()).sum::<usize>();
            black_box(len)
        });
    });

    group.bench_function("string_batch", |b| {
        b.iter(|| {
            let branch = tree.branch("v_str").expect("branch v_str");
            let iter = branch
                .as_string_batch_iter(4096)
                .expect("string batch iter");
            let len = iter
                .map(|batch| {
                    let b = batch.expect("string batch");
                    b.bytes.len()
                })
                .sum::<usize>();
            black_box(len)
        });
    });

    #[cfg(feature = "derive")]
    {
        use oxyroot::ReadFromTree;

        #[derive(ReadFromTree)]
        struct Row {
            v_f64: f64,
            v_i32: i32,
        }

        group.bench_function("derive_read_from_tree", |b| {
            b.iter(|| {
                // Accumulate both fields so the compiler cannot prove them
                // dead: the benchmark really decodes every entry.
                let mut acc = 0.0f64;
                let mut rows = 0usize;
                for row in Row::from_tree(&tree).expect("from_tree") {
                    let row = row.expect("row");
                    acc += row.v_f64 * row.v_i32 as f64;
                    rows += 1;
                }
                black_box((acc, rows))
            });
        });
    }

    drop(file);
    drop(temp);
    group.finish();
}

/// Benchmark group: concurrent branch reads across 1/2/4 threads.
fn bench_read_parallel(c: &mut Criterion) {
    let mut group = c.benchmark_group("read_parallel");
    let branch_names = ["b0", "b1", "b2", "b3"];
    group.throughput(Throughput::Elements(
        (PARALLEL_N * branch_names.len()) as u64,
    ));

    let temp = setup_parallel();
    let mut file = RootFile::open(temp.path()).expect("open parallel fixture");
    let tree = file.get_tree("bench").expect("get parallel tree");

    for threads in [1usize, 2, 4] {
        // Strong scaling: every `threads` setting reads ALL branches, partitioned
        // across the workers. `chunk_size` must divide `branch_names.len()`,
        // otherwise integer division would silently drop the trailing branches
        // (e.g. 3 threads -> chunk_size 1 -> only 3 of 4 branches read).
        assert_eq!(branch_names.len() % threads, 0);
        let chunk_size = branch_names.len() / threads;
        group.bench_function(BenchmarkId::new("threads", threads), |b| {
            b.iter(|| {
                // Spawn ALL branch threads first, then join them, so the
                // per-thread decompression work actually runs concurrently
                // (same pattern as tests/thread_safety.rs).
                std::thread::scope(|s| {
                    let mut handles = Vec::with_capacity(threads);
                    for (worker_idx, chunk) in branch_names.chunks(chunk_size).enumerate() {
                        let tree_ref = black_box(&tree);
                        let handle = s.spawn(move || {
                            let mut total = 0.0f64;
                            for &name in chunk {
                                let branch = tree_ref.branch(name).expect("branch");
                                let iter = branch.as_iter::<f64>().expect("iter");
                                total += iter
                                    .map(|v| v.expect("value"))
                                    .fold(0.0f64, |acc, v| acc + black_box(v));
                            }
                            black_box((worker_idx, total))
                        });
                        handles.push(handle);
                    }
                    handles
                        .into_iter()
                        .map(|h| h.join().expect("thread"))
                        .collect::<Vec<_>>()
                })
            });
        });
    }

    drop(file);
    drop(temp);
    group.finish();
}

/// Benchmark group: large single-branch reads and tail-slicing baselines.
fn bench_read_large(c: &mut Criterion) {
    let mut group = c.benchmark_group("read_large");
    group.sampling_mode(SamplingMode::Flat);

    {
        let temp = setup_large_uncompressed();
        let mut file = RootFile::open(temp.path()).expect("open large uncompressed fixture");
        let tree = file.get_tree("bench").expect("get large uncompressed tree");
        group.throughput(Throughput::Elements(LARGE_N as u64));
        group.bench_function("open_f64_128mb", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch.as_iter::<f64>().expect("iter f64");
                let sum = iter
                    .map(|v| v.expect("value"))
                    .fold(0.0f64, |acc, v| acc + black_box(v));
                black_box(sum)
            });
        });
        #[cfg(feature = "parallel")]
        group.bench_function("open_f64_128mb_par", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch
                    .as_par_batch_iter::<f64>(4096)
                    .expect("par batch iter f64");
                let mut sum = 0.0f64;
                for batch in iter {
                    for v in batch.expect("batch") {
                        sum += black_box(v);
                    }
                }
                black_box(sum)
            });
        });
        drop(tree);
        drop(file);
        drop(temp);
    }

    {
        let temp = setup_single_branch_zstd();
        let mut file = RootFile::open(temp.path()).expect("open single-branch zstd fixture");
        let tree = file.get_tree("bench").expect("get single-branch zstd tree");
        group.throughput(Throughput::Elements(SINGLE_BRANCH_N as u64));
        group.bench_function("single_branch_zstd", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch.as_iter::<f64>().expect("iter f64");
                let sum = iter
                    .map(|v| v.expect("value"))
                    .fold(0.0f64, |acc, v| acc + black_box(v));
                black_box(sum)
            });
        });
        #[cfg(feature = "parallel")]
        group.bench_function("single_branch_zstd_par", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch.as_par_iter::<f64>().expect("par iter f64");
                let sum = iter
                    .map(|v| v.expect("value"))
                    .fold(0.0f64, |acc, v| acc + black_box(v));
                black_box(sum)
            });
        });
        #[cfg(feature = "parallel")]
        group.bench_function("single_branch_zstd_par_batch", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch
                    .as_par_batch_iter::<f64>(4096)
                    .expect("par batch iter f64");
                let mut sum = 0.0f64;
                for batch in iter {
                    for v in batch.expect("batch") {
                        sum += black_box(v);
                    }
                }
                black_box(sum)
            });
        });
        drop(tree);
        drop(file);
        drop(temp);
    }

    {
        let temp = setup_slice_fixture();
        let mut file = RootFile::open(temp.path()).expect("open slice fixture");
        let tree = file.get_tree("bench").expect("get slice tree");
        group.throughput(Throughput::Elements((SLICE_N - SLICE_SKIP) as u64));
        group.bench_function("slice_tail_skip", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch.as_iter::<f64>().expect("iter f64");
                let sum = iter
                    .skip(SLICE_SKIP)
                    .map(|v| v.expect("value"))
                    .fold(0.0f64, |acc, v| acc + black_box(v));
                black_box(sum)
            });
        });
        group.bench_function("slice_tail_range", |b| {
            b.iter(|| {
                let branch = tree.branch("v_f64").expect("branch v_f64");
                let iter = branch
                    .as_iter_range::<f64>(SLICE_SKIP as u64..SLICE_N as u64)
                    .expect("iter range f64");
                let sum = iter
                    .map(|v| v.expect("value"))
                    .fold(0.0f64, |acc, v| acc + black_box(v));
                black_box(sum)
            });
        });
        drop(tree);
        drop(file);
        drop(temp);
    }

    group.finish();
}

criterion_group! {
    name = benches;
    config = read_criterion_config();
    targets = bench_read_primitives, bench_read_compression, bench_read_containers_and_derive, bench_read_parallel, bench_read_large
}
criterion_main!(benches);
