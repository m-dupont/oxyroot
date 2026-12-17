// Standalone Geant4 generator for `subdirs.root` (histograms and ntuples inside TDirectory subdirectories).
// Build & run:
//   g++ -std=c++17 $(geant4-config --cflags) gen_subdirs.cc $(geant4-config --libs) -o gen_subdirs && ./gen_subdirs

#include "G4AnalysisManager.hh"

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);
    man->SetHistoDirectoryName("histos");
    man->SetNtupleDirectoryName("ntuples");

    const G4int h_sub = man->CreateH1("h_sub", "Subdir histo", 3, 0.0, 3.0);

    const G4int nt_sub = man->CreateNtuple("nt_sub", "Subdir ntuple");
    man->CreateNtupleIColumn(nt_sub, "i");
    man->CreateNtupleDColumn(nt_sub, "d");
    man->FinishNtuple(nt_sub);

    if (!man->OpenFile("subdirs.root")) return 1;

    man->FillH1(h_sub, 0.5);
    man->FillH1(h_sub, 2.5, 2.0);

    for (int k = 0; k < 6; ++k) {
        man->FillNtupleIColumn(nt_sub, 0, k * 3);
        man->FillNtupleDColumn(nt_sub, 1, static_cast<double>(k) * 0.5);
        man->AddNtupleRow(nt_sub);
    }

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
