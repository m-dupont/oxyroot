// ROOT 6.40.06 runner for the cross-engine comparison benchmark harness.
// Emits one JSON line per case to stdout.

#include <Compression.h>
#include <RConfigure.h>
#ifdef R__HAS_VDT
#undef R__HAS_VDT
#endif
#include <ROOT/RDataFrame.hxx>
#include <TFile.h>
#include <TTree.h>
#include <TTreeReader.h>
#include <TTreeReaderArray.h>
#include <TTreeReaderValue.h>

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <functional>
#include <string>
#include <vector>

namespace fs = std::filesystem;
using Clock = std::chrono::steady_clock;

static inline double f64_at(size_t i) {
    return static_cast<double>(i) * 0.5 + 1.25;
}

static inline int32_t i32_at(size_t i) {
    return static_cast<int32_t>((i * 13) % 997);
}

static void emit_json(const char* engine, const char* case_name, double median_ms, double checksum) {
    std::printf(
        "{\"engine\":\"%s\",\"case\":\"%s\",\"median_ms\":%.4f,\"checksum\":%.6f,\"status\":\"ok\"}\n",
        engine,
        case_name,
        median_ms,
        checksum
    );
    std::fflush(stdout);
}

static double run_timed(int warmup, int runs, const std::function<double()>& fn, double& out_checksum) {
    for (int i = 0; i < warmup; ++i) {
        out_checksum = fn();
    }
    std::vector<double> times;
    times.reserve(static_cast<size_t>(runs));
    for (int i = 0; i < runs; ++i) {
        auto t0 = Clock::now();
        out_checksum = fn();
        auto t1 = Clock::now();
        double ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
        times.push_back(ms);
    }
    std::sort(times.begin(), times.end());
    return times[times.size() / 2];
}

static double bench_branch_f64(const fs::path& path) {
    TFile f(path.c_str(), "READ");
    auto* tree = f.Get<TTree>("bench");
    auto* br = tree->GetBranch("v_f64");
    double v_f64 = 0.0;
    br->SetAddress(&v_f64);
    const Long64_t n = br->GetEntries();
    double sum = 0.0;
    for (Long64_t i = 0; i < n; ++i) {
        br->GetEntry(i);
        sum += v_f64;
    }
    return sum;
}

static double bench_reader_f64(const fs::path& path) {
    TFile f(path.c_str(), "READ");
    TTreeReader reader("bench", &f);
    TTreeReaderValue<double> val(reader, "v_f64");
    double sum = 0.0;
    while (reader.Next()) {
        sum += *val;
    }
    return sum;
}

static double bench_rdf_f64(const fs::path& path) {
    ROOT::RDataFrame df("bench", path.c_str());
    auto sum = df.Sum<double>("v_f64");
    return *sum;
}

static double bench_reader_vec_f64(const fs::path& path) {
    TFile f(path.c_str(), "READ");
    TTreeReader reader("bench", &f);
    TTreeReaderArray<double> arr(reader, "v_vec");
    uint64_t count = 0;
    while (reader.Next()) {
        count += arr.GetSize();
    }
    return static_cast<double>(count);
}

static double bench_reader_string(const fs::path& path) {
    TFile f(path.c_str(), "READ");
    TTreeReader reader("bench", &f);
    TTreeReaderValue<std::string> str(reader, "v_str");
    uint64_t len = 0;
    while (reader.Next()) {
        len += str->size();
    }
    return static_cast<double>(len);
}

static double bench_slice_tail(const fs::path& path) {
    TFile f(path.c_str(), "READ");
    auto* tree = f.Get<TTree>("bench");
    auto* br = tree->GetBranch("v_f64");
    double v_f64 = 0.0;
    br->SetAddress(&v_f64);
    double sum = 0.0;
    for (Long64_t i = 999'000; i < 1'000'000; ++i) {
        br->GetEntry(i);
        sum += v_f64;
    }
    return sum;
}

static double bench_write_scalars(
    const fs::path& out_path,
    int compression,
    int bufsize,
    const std::vector<double>& f64s,
    const std::vector<int32_t>& i32s
) {
    TFile f(out_path.c_str(), "RECREATE", "", compression);
    TTree t("bench", "bench");
    double v_f64 = 0.0;
    int32_t v_i32 = 0;
    t.Branch("v_f64", &v_f64, "v_f64/D", bufsize);
    t.Branch("v_i32", &v_i32, "v_i32/I", bufsize);
    const size_t n = f64s.size();
    for (size_t i = 0; i < n; ++i) {
        v_f64 = f64s[i];
        v_i32 = i32s[i];
        t.Fill();
    }
    t.Write();
    f.Close();
    return static_cast<double>(n);
}

static std::string get_arg(int argc, char** argv, const char* name, const char* def) {
    for (int i = 1; i + 1 < argc; ++i) {
        if (std::string(argv[i]) == name) {
            return argv[i + 1];
        }
    }
    return def;
}

int main(int argc, char** argv) {
    fs::path fixtures = get_arg(argc, argv, "--fixtures", "/tmp/oxyroot-compare/fixtures");
    fs::path workdir = get_arg(argc, argv, "--workdir", "/tmp/oxyroot-compare");
    int warmup = std::atoi(get_arg(argc, argv, "--warmup", "1").c_str());
    int runs = std::atoi(get_arg(argc, argv, "--runs", "7").c_str());
    std::string mode = get_arg(argc, argv, "--mode", "1t");

    double cs = 0.0;

    if (mode == "4t") {
        ROOT::EnableImplicitMT(4);
        double ms = 0.0;
        ms = run_timed(warmup, runs, [&]() { return bench_rdf_f64(fixtures / "f64_128mb.root"); }, cs);
        emit_json("ROOT RDataFrame (4T)", "read_f64_128mb_4t", ms, cs);

        ms = run_timed(warmup, runs, [&]() { return bench_rdf_f64(fixtures / "f64_32mb_lz4.root"); }, cs);
        emit_json("ROOT RDataFrame (4T)", "read_f64_32mb_lz4_4t", ms, cs);

        ms = run_timed(warmup, runs, [&]() { return bench_rdf_f64(fixtures / "f64_32mb_zstd.root"); }, cs);
        emit_json("ROOT RDataFrame (4T)", "read_f64_32mb_zstd_4t", ms, cs);
        return 0;
    }

    double ms = 0.0;

    // SetBranchAddress 1T (classic low-overhead scalar read)
    ms = run_timed(warmup, runs, [&]() { return bench_branch_f64(fixtures / "f64_128mb.root"); }, cs);
    emit_json("ROOT SetBranchAddress", "read_f64_128mb", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_branch_f64(fixtures / "f64_32mb_lz4.root"); }, cs);
    emit_json("ROOT SetBranchAddress", "read_f64_32mb_lz4", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_branch_f64(fixtures / "f64_32mb_zstd.root"); }, cs);
    emit_json("ROOT SetBranchAddress", "read_f64_32mb_zstd", ms, cs);

    // TTreeReader 1T
    ms = run_timed(warmup, runs, [&]() { return bench_reader_f64(fixtures / "f64_128mb.root"); }, cs);
    emit_json("ROOT TTreeReader", "read_f64_128mb", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_reader_f64(fixtures / "f64_32mb_lz4.root"); }, cs);
    emit_json("ROOT TTreeReader", "read_f64_32mb_lz4", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_reader_f64(fixtures / "f64_32mb_zstd.root"); }, cs);
    emit_json("ROOT TTreeReader", "read_f64_32mb_zstd", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_reader_vec_f64(fixtures / "containers.root"); }, cs);
    emit_json("ROOT TTreeReader", "read_vec_f64", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_reader_string(fixtures / "containers.root"); }, cs);
    emit_json("ROOT TTreeReader", "read_string", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_slice_tail(fixtures / "slice_1m.root"); }, cs);
    emit_json("ROOT GetEntry", "read_slice_tail", ms, cs);

    // RDataFrame 1T
    ms = run_timed(warmup, runs, [&]() { return bench_rdf_f64(fixtures / "f64_128mb.root"); }, cs);
    emit_json("ROOT RDataFrame (1T)", "read_f64_128mb", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_rdf_f64(fixtures / "f64_32mb_lz4.root"); }, cs);
    emit_json("ROOT RDataFrame (1T)", "read_f64_32mb_lz4", ms, cs);

    ms = run_timed(warmup, runs, [&]() { return bench_rdf_f64(fixtures / "f64_32mb_zstd.root"); }, cs);
    emit_json("ROOT RDataFrame (1T)", "read_f64_32mb_zstd", ms, cs);

    // Writes (500k f64 + i32), pre-allocated outside the timed loop.
    const size_t n_write = 500'000;
    std::vector<double> f64s(n_write);
    std::vector<int32_t> i32s(n_write);
    for (size_t i = 0; i < n_write; ++i) {
        f64s[i] = f64_at(i);
        i32s[i] = i32_at(i);
    }
    const int comp_none = 0;
    const int comp_lz4 = ROOT::CompressionSettings(ROOT::RCompressionSetting::EAlgorithm::kLZ4, 4);
    const int comp_zstd = ROOT::CompressionSettings(ROOT::RCompressionSetting::EAlgorithm::kZSTD, 5);

    const int buf_32k = 32 * 1024;
    const int buf_256k = 256 * 1024;

    auto out_none_32k = workdir / "out_root_none_32k.root";
    ms = run_timed(warmup, runs, [&]() { return bench_write_scalars(out_none_32k, comp_none, buf_32k, f64s, i32s); }, cs);
    fs::remove(out_none_32k);
    emit_json("ROOT TTree::Fill (32KiB)", "write_scalars_none", ms, cs);

    auto out_none_256k = workdir / "out_root_none_256k.root";
    ms = run_timed(warmup, runs, [&]() { return bench_write_scalars(out_none_256k, comp_none, buf_256k, f64s, i32s); }, cs);
    fs::remove(out_none_256k);
    emit_json("ROOT TTree::Fill (256KiB)", "write_scalars_none", ms, cs);

    auto out_lz4_32k = workdir / "out_root_lz4_32k.root";
    ms = run_timed(warmup, runs, [&]() { return bench_write_scalars(out_lz4_32k, comp_lz4, buf_32k, f64s, i32s); }, cs);
    fs::remove(out_lz4_32k);
    emit_json("ROOT TTree::Fill (32KiB)", "write_scalars_lz4", ms, cs);

    auto out_lz4_256k = workdir / "out_root_lz4_256k.root";
    ms = run_timed(warmup, runs, [&]() { return bench_write_scalars(out_lz4_256k, comp_lz4, buf_256k, f64s, i32s); }, cs);
    fs::remove(out_lz4_256k);
    emit_json("ROOT TTree::Fill (256KiB)", "write_scalars_lz4", ms, cs);

    auto out_zstd_32k = workdir / "out_root_zstd_32k.root";
    ms = run_timed(warmup, runs, [&]() { return bench_write_scalars(out_zstd_32k, comp_zstd, buf_32k, f64s, i32s); }, cs);
    fs::remove(out_zstd_32k);
    emit_json("ROOT TTree::Fill (32KiB)", "write_scalars_zstd", ms, cs);

    auto out_zstd_256k = workdir / "out_root_zstd_256k.root";
    ms = run_timed(warmup, runs, [&]() { return bench_write_scalars(out_zstd_256k, comp_zstd, buf_256k, f64s, i32s); }, cs);
    fs::remove(out_zstd_256k);
    emit_json("ROOT TTree::Fill (256KiB)", "write_scalars_zstd", ms, cs);

    return 0;
}
