//! Create, fill, label, write, and read back `TH1D` histograms (uniform,
//! variable-binned, weighted with `sumw2`, and alphanumeric bin labels).

use oxyroot::{RootFile, TH1D};

fn main() {
    let path =
        std::env::temp_dir().join(format!("oxyroot_example_th1d_{}.root", std::process::id()));

    {
        let mut file = RootFile::create(&path).expect("cannot create file");

        // 1. Uniform-binning histogram with underflow and overflow.
        let mut h_unif = TH1D::new("h_unif", "Uniform;x [GeV];Events", 4, 0.0, 4.0);
        h_unif.fill(-1.0); // underflow
        h_unif.fill(0.5);
        h_unif.fill(1.5);
        h_unif.fill(1.5);
        h_unif.fill(5.0); // overflow
        h_unif.write(&mut file).expect("write h_unif");

        // 2. Variable-binning weighted histogram (auto-enables sumw2).
        let mut h_var = TH1D::new_variable("h_var", "Variable;pT;Weights", &[0.0, 1.0, 3.0, 7.0]);
        h_var.fill_weight(0.5, 2.0);
        h_var.fill_weight(2.0, 1.5);
        h_var.fill_weight(5.0, 0.5);
        file.put("h_var", &h_var).expect("put h_var");

        // 3. Labeled bins (0-based indexing).
        let mut h_lab = TH1D::new("h_lab", "Categories;;Count", 3, 0.0, 3.0);
        h_lab.xaxis_mut().set_labels(["muon", "electron", "pion"]);
        h_lab.set_bin_content(0, 12.0);
        h_lab.set_bin_content(1, 7.0);
        h_lab.set_bin_content(2, 19.0);
        h_lab.write(&mut file).expect("write h_lab");

        file.close().expect("cannot close file");
    }

    {
        let mut file = RootFile::open(&path).expect("cannot open file");

        let h_unif = file.get_th1d("h_unif").expect("read h_unif");
        assert_eq!(h_unif.values(), &[1.0, 2.0, 0.0, 0.0]);
        assert_eq!(h_unif.underflow(), 1.0);
        assert_eq!(h_unif.overflow(), 1.0);
        println!(
            "h_unif: entries={}, mean={:.3}, std_dev={:.3}, integral={}",
            h_unif.entries(),
            h_unif.mean(),
            h_unif.std_dev(),
            h_unif.integral()
        );

        let h_var: TH1D = file.get("h_var").expect("read h_var");
        assert!(h_var.has_sumw2());
        println!(
            "h_var: edges={:?}, values={:?}, errors={:?}, integral_with_width={}",
            h_var.edges(),
            h_var.values(),
            h_var.errors(),
            h_var.integral_with_width()
        );

        let h_lab = file.get_th1d("h_lab").expect("read h_lab");
        println!(
            "h_lab: labels={:?}, values={:?}",
            h_lab.xaxis().labels(),
            h_lab.values()
        );
    }

    let _ = std::fs::remove_file(&path);
}
