// Standalone Geant4 generator for `row_wise.root` (multi-basket row-wise ntuple with strings and vectors).
// Build & run:
//   g++ -std=c++17 $(geant4-config --cflags) gen_row_wise.cc $(geant4-config --libs) -o gen_row_wise && ./gen_row_wise

#include "G4AnalysisManager.hh"
#include <string>
#include <vector>

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);
    man->SetNtupleRowWise(true);
    man->SetBasketSize(256);

    std::vector<int> vi;
    std::vector<double> vd;

    const G4int nt = man->CreateNtuple("rw_nt", "Row-wise ntuple");
    man->CreateNtupleIColumn(nt, "i");
    man->CreateNtupleFColumn(nt, "f");
    man->CreateNtupleDColumn(nt, "d");
    man->CreateNtupleSColumn(nt, "s");
    man->CreateNtupleIColumn(nt, "vi", vi);
    man->CreateNtupleDColumn(nt, "vd", vd);
    man->FinishNtuple(nt);

    if (!man->OpenFile("row_wise.root")) return 1;

    for (int row = 0; row < 80; ++row) {
        man->FillNtupleIColumn(nt, 0, row * 2);
        man->FillNtupleFColumn(nt, 1, static_cast<float>(row) * 0.25f);
        man->FillNtupleDColumn(nt, 2, static_cast<double>(row) * 1.5);

        std::string s;
        if (row == 0) {
            s = "";
        } else if (row == 5) {
            s = std::string(260, 'z');
        } else {
            s = "row_" + std::to_string(row);
        }
        man->FillNtupleSColumn(nt, 3, s);

        vi.clear();
        for (int j = 0; j < (row % 5); ++j) {
            vi.push_back(row * 100 + j);
        }
        vd.clear();
        for (int j = 0; j < ((row + 2) % 4); ++j) {
            vd.push_back(static_cast<double>(row) + 0.1 * j);
        }

        man->AddNtupleRow(nt);
    }

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
