// Standalone Geant4 generator for `col_wise.root` (single & multi-basket column-wise ntuples).
// Build & run:
//   g++ -std=c++17 $(geant4-config --cflags) gen_col_wise.cc $(geant4-config --libs) -o gen_col_wise && ./gen_col_wise

#include "G4AnalysisManager.hh"
#include <string>
#include <vector>

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);
    man->SetBasketSize(256);

    std::vector<int> vi_small;
    std::vector<double> vd_small;
    std::vector<std::string> vs_small;

    const G4int nt_small = man->CreateNtuple("nt_small", "Small col-wise");
    man->CreateNtupleIColumn(nt_small, "i");
    man->CreateNtupleFColumn(nt_small, "f");
    man->CreateNtupleDColumn(nt_small, "d");
    man->CreateNtupleSColumn(nt_small, "s");
    man->CreateNtupleIColumn(nt_small, "vi", vi_small);
    man->CreateNtupleDColumn(nt_small, "vd", vd_small);
    man->CreateNtupleSColumn(nt_small, "vs", vs_small);
    man->FinishNtuple(nt_small);

    std::vector<int> vi_multi;
    std::vector<double> vd_multi;
    std::vector<std::string> vs_multi;

    const G4int nt_multi = man->CreateNtuple("nt_multi", "Multi-basket col-wise");
    man->CreateNtupleIColumn(nt_multi, "i");
    man->CreateNtupleFColumn(nt_multi, "f");
    man->CreateNtupleDColumn(nt_multi, "d");
    man->CreateNtupleSColumn(nt_multi, "s");
    man->CreateNtupleIColumn(nt_multi, "vi", vi_multi);
    man->CreateNtupleDColumn(nt_multi, "vd", vd_multi);
    man->CreateNtupleSColumn(nt_multi, "vs", vs_multi);
    man->FinishNtuple(nt_multi);

    if (!man->OpenFile("col_wise.root")) return 1;

    for (int k = 0; k < 5; ++k) {
        man->FillNtupleIColumn(nt_small, 0, k * 10);
        man->FillNtupleFColumn(nt_small, 1, static_cast<float>(k) + 0.25f);
        man->FillNtupleDColumn(nt_small, 2, static_cast<double>(k) * 1.5);
        man->FillNtupleSColumn(nt_small, 3, "small_" + std::to_string(k));
        vi_small = {k, k + 1};
        vd_small = {static_cast<double>(k), static_cast<double>(k) + 0.5};
        vs_small = {"a" + std::to_string(k), "b" + std::to_string(k)};
        man->AddNtupleRow(nt_small);
    }

    for (int k = 0; k < 120; ++k) {
        man->FillNtupleIColumn(nt_multi, 0, k);
        man->FillNtupleFColumn(nt_multi, 1, static_cast<float>(k) * 0.5f);
        man->FillNtupleDColumn(nt_multi, 2, static_cast<double>(k) * 2.25);
        man->FillNtupleSColumn(nt_multi, 3, "row_" + std::to_string(k));
        vi_multi.clear();
        vd_multi.clear();
        vs_multi.clear();
        for (int j = 0; j < (k % 4); ++j) {
            vi_multi.push_back(k * 10 + j);
            vd_multi.push_back(static_cast<double>(k) + 0.1 * j);
            vs_multi.push_back("e" + std::to_string(j));
        }
        man->AddNtupleRow(nt_multi);
    }

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
