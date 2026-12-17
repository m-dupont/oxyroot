// Standalone Geant4 generator for `histos.root` (TH1D with uniform and variable bins).
// Build & run:
//   g++ -std=c++17 $(geant4-config --cflags) gen_th1d.cc $(geant4-config --libs) -o gen_th1d && ./gen_th1d

#include "G4AnalysisManager.hh"
#include <vector>

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);

    const G4int h_unif = man->CreateH1("h_unif", "Uniform spectrum", 4, 0.0, 4.0);
    man->SetH1XAxisTitle(h_unif, "Energy [MeV]");
    man->SetH1YAxisTitle(h_unif, "Counts");

    const G4int h_var = man->CreateH1("h_var", "Variable bins", std::vector<G4double>{0.0, 1.0, 3.0, 7.0});

    if (!man->OpenFile("histos.root")) return 1;

    man->FillH1(h_unif, -1.0, 1.0); // underflow
    man->FillH1(h_unif, 0.5, 1.0);
    man->FillH1(h_unif, 1.5, 2.5);
    man->FillH1(h_unif, 3.5, 1.5);
    man->FillH1(h_unif, 5.0, 2.0); // overflow

    man->FillH1(h_var, 0.5, 2.0);
    man->FillH1(h_var, 2.0, 3.0);
    man->FillH1(h_var, 5.0, 1.5);

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
