// Generates standard ROOT 6.40.06 fixtures (default 32 KiB baskets) shared
// by all engines in the cross-engine comparison benchmark harness.

#include <TFile.h>
#include <TTree.h>
#include <Compression.h>

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <string>
#include <vector>

namespace fs = std::filesystem;

static inline double f64_at(size_t i) {
    return static_cast<double>(i) * 0.5 + 1.25;
}

static inline std::string string_at(size_t i) {
    return "row_" + std::to_string(i);
}

static void write_f64_fixture(const fs::path& path, size_t n, int compression) {
    TFile f(path.c_str(), "RECREATE", "", compression);
    if (f.IsZombie()) {
        std::fprintf(stderr, "Failed to create %s\n", path.c_str());
        std::exit(1);
    }
    TTree t("bench", "bench");
    double v_f64 = 0.0;
    t.Branch("v_f64", &v_f64, "v_f64/D");
    for (size_t i = 0; i < n; ++i) {
        v_f64 = f64_at(i);
        t.Fill();
    }
    t.Write();
    f.Close();
    std::printf("wrote %s (%zu entries, compression=%d)\n", path.c_str(), n, compression);
}

static void write_containers_fixture(const fs::path& path, size_t n) {
    TFile f(path.c_str(), "RECREATE", "", 0);
    if (f.IsZombie()) {
        std::fprintf(stderr, "Failed to create %s\n", path.c_str());
        std::exit(1);
    }
    TTree t("bench", "bench");
    std::vector<double> v_vec;
    std::string v_str;
    t.Branch("v_vec", &v_vec);
    t.Branch("v_str", &v_str);
    v_vec.resize(4);
    for (size_t i = 0; i < n; ++i) {
        v_vec[0] = f64_at(i);
        v_vec[1] = f64_at(i + 1);
        v_vec[2] = f64_at(i + 2);
        v_vec[3] = f64_at(i + 3);
        v_str = string_at(i);
        t.Fill();
    }
    t.Write();
    f.Close();
    std::printf("wrote %s (%zu entries, uncompressed)\n", path.c_str(), n);
}

int main(int argc, char** argv) {
    if (argc < 2) {
        std::fprintf(stderr, "Usage: %s <fixtures_dir>\n", argv[0]);
        return 1;
    }
    fs::path dir(argv[1]);
    fs::create_directories(dir);

    const int comp_none = 0;
    const int comp_lz4 = ROOT::CompressionSettings(ROOT::RCompressionSetting::EAlgorithm::kLZ4, 4);
    const int comp_zstd = ROOT::CompressionSettings(ROOT::RCompressionSetting::EAlgorithm::kZSTD, 5);

    write_f64_fixture(dir / "f64_128mb.root", 16'000'000, comp_none);
    write_f64_fixture(dir / "f64_32mb_lz4.root", 4'000'000, comp_lz4);
    write_f64_fixture(dir / "f64_32mb_zstd.root", 4'000'000, comp_zstd);
    write_containers_fixture(dir / "containers.root", 200'000);
    write_f64_fixture(dir / "slice_1m.root", 1'000'000, comp_none);
    return 0;
}
