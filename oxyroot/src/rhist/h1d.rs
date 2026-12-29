use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{
    Marshaler, RVersioner, Unmarshaler, ensure_maximum_supported_version,
    ensure_minimum_supported_version,
};
use crate::rcont::ArrayD;
use crate::rhist::axis::TAxis;
use crate::rhist::h1::H1;
use crate::root::traits::{Named, Object};
use crate::{RootFile, factory_fn_register_impl, rbase, rvers};

/// 1-D histogram with `f64` (`Double_t`) bin contents, equivalent to ROOT's
/// `TH1D`.
///
/// Interior bins are indexed 0-based (`0..self.nbins()`), matching idiomatic
/// Rust slices and `uproot` conventions. Underflow and overflow bins are
/// exposed via [`TH1D::underflow`], [`TH1D::overflow`], and
/// [`TH1D::values_with_flow`].
#[derive(Debug, Clone)]
pub struct TH1D {
    h1: H1,
    data: ArrayD,
}

impl Default for TH1D {
    fn default() -> Self {
        Self::new("", "", 1, 0.0, 1.0)
    }
}

impl TH1D {
    /// Create a 1-D histogram with `nbins` uniform bins spanning `[xlow, xup)`.
    pub fn new(
        name: impl Into<String>,
        title: impl Into<String>,
        nbins: usize,
        xlow: f64,
        xup: f64,
    ) -> Self {
        let mut h1 = H1 {
            named: rbase::Named::default()
                .with_name(name.into())
                .with_title(title.into()),
            xaxis: TAxis::new_uniform("xaxis", nbins, xlow, xup),
            ncells: (nbins + 2) as i32,
            ..Default::default()
        };
        let ncells = h1.ncells as usize;
        h1.xaxis.set_title("");
        Self {
            h1,
            data: ArrayD::new(vec![0.0; ncells]),
        }
    }

    /// Create a 1-D histogram with variable-width bins defined by `edges`
    /// (`edges.len() == nbins + 1`, strictly increasing).
    pub fn new_variable(name: impl Into<String>, title: impl Into<String>, edges: &[f64]) -> Self {
        let xaxis = TAxis::new_variable("xaxis", edges);
        let ncells = xaxis.nbins() + 2;
        let h1 = H1 {
            named: rbase::Named::default()
                .with_name(name.into())
                .with_title(title.into()),
            xaxis,
            ncells: ncells as i32,
            ..Default::default()
        };
        Self {
            h1,
            data: ArrayD::new(vec![0.0; ncells]),
        }
    }

    /// Histogram key name.
    pub fn name(&self) -> &str {
        self.h1.named.name()
    }

    /// Histogram title.
    pub fn title(&self) -> &str {
        self.h1.named.title()
    }

    /// Set the histogram name.
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.h1.named.name = name.into();
    }

    /// Set the histogram title.
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.h1.named.title = title.into();
    }

    /// Number of interior bins (excluding underflow and overflow).
    pub fn nbins(&self) -> usize {
        self.h1.xaxis.nbins()
    }

    /// Immutable reference to the X axis.
    pub fn xaxis(&self) -> &TAxis {
        &self.h1.xaxis
    }

    /// Mutable reference to the X axis.
    pub fn xaxis_mut(&mut self) -> &mut TAxis {
        &mut self.h1.xaxis
    }

    /// Immutable reference to the Y axis.
    pub fn yaxis(&self) -> &TAxis {
        &self.h1.yaxis
    }

    /// Mutable reference to the Y axis.
    pub fn yaxis_mut(&mut self) -> &mut TAxis {
        &mut self.h1.yaxis
    }

    /// Immutable reference to the Z axis.
    pub fn zaxis(&self) -> &TAxis {
        &self.h1.zaxis
    }

    /// Mutable reference to the Z axis.
    pub fn zaxis_mut(&mut self) -> &mut TAxis {
        &mut self.h1.zaxis
    }

    /// Slice of the interior bin contents (`0..nbins`).
    pub fn values(&self) -> &[f64] {
        let n = self.nbins();
        if self.data.data.len() < n + 2 {
            return &[];
        }
        &self.data.data[1..=n]
    }

    /// Slice of all bin contents including underflow (`[0]`) and overflow
    /// (`[nbins + 1]`).
    pub fn values_with_flow(&self) -> &[f64] {
        &self.data.data
    }

    /// Content of 0-based interior bin `bin` (`0..nbins`).
    pub fn bin_content(&self, bin: usize) -> f64 {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        self.data.data[bin + 1]
    }

    /// Set the content of 0-based interior bin `bin` (`0..nbins`).
    ///
    /// Mirrors ROOT's `TH1::SetBinContent`: increments `entries` by 1 and resets
    /// `tsumw` to `0.0` so [`TH1D::mean`] / [`TH1D::std_dev`] compute binned
    /// statistics.
    pub fn set_bin_content(&mut self, bin: usize, value: f64) {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        self.data.data[bin + 1] = value;
        self.h1.entries += 1.0;
        self.h1.tsumw = 0.0;
    }

    /// Underflow bin content.
    pub fn underflow(&self) -> f64 {
        self.data.data.first().copied().unwrap_or(0.0)
    }

    /// Set the underflow bin content.
    pub fn set_underflow(&mut self, value: f64) {
        if let Some(slot) = self.data.data.first_mut() {
            *slot = value;
            self.h1.entries += 1.0;
            self.h1.tsumw = 0.0;
        }
    }

    /// Overflow bin content.
    pub fn overflow(&self) -> f64 {
        let idx = self.nbins() + 1;
        self.data.data.get(idx).copied().unwrap_or(0.0)
    }

    /// Set the overflow bin content.
    pub fn set_overflow(&mut self, value: f64) {
        let idx = self.nbins() + 1;
        if let Some(slot) = self.data.data.get_mut(idx) {
            *slot = value;
            self.h1.entries += 1.0;
            self.h1.tsumw = 0.0;
        }
    }

    /// Enable storage of sum of squares of weights (`fSumw2`), initializing
    /// from existing bin contents if `entries > 0`.
    pub fn enable_sumw2(&mut self) {
        let ncells = self.data.data.len();
        if self.h1.sumw2.data.len() == ncells {
            return;
        }
        if self.h1.entries > 0.0 {
            self.h1.sumw2.data = self.data.data.iter().map(|v| v.abs()).collect();
        } else {
            self.h1.sumw2.data = vec![0.0; ncells];
        }
    }

    /// Whether explicit `fSumw2` weights are stored.
    pub fn has_sumw2(&self) -> bool {
        !self.h1.sumw2.data.is_empty()
    }

    /// Interior bin `sumw2` slice (`0..nbins`), if `sumw2` is enabled.
    pub fn sumw2(&self) -> Option<&[f64]> {
        let n = self.nbins();
        if self.h1.sumw2.data.len() < n + 2 {
            return None;
        }
        Some(&self.h1.sumw2.data[1..=n])
    }

    /// Full `sumw2` slice including underflow and overflow, if enabled.
    pub fn sumw2_with_flow(&self) -> Option<&[f64]> {
        if self.h1.sumw2.data.is_empty() {
            None
        } else {
            Some(&self.h1.sumw2.data)
        }
    }

    /// Error of 0-based interior bin `bin` (`0..nbins`).
    pub fn bin_error(&self, bin: usize) -> f64 {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        if self.h1.sumw2.data.len() > bin + 1 {
            self.h1.sumw2.data[bin + 1].sqrt()
        } else {
            self.data.data[bin + 1].abs().sqrt()
        }
    }

    /// Set the error of 0-based interior bin `bin` (`0..nbins`), enabling
    /// `sumw2` if not already enabled.
    pub fn set_bin_error(&mut self, bin: usize, error: f64) {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        self.enable_sumw2();
        self.h1.sumw2.data[bin + 1] = error * error;
    }

    /// Per-bin errors (`0..nbins`).
    pub fn errors(&self) -> Vec<f64> {
        (0..self.nbins()).map(|i| self.bin_error(i)).collect()
    }

    /// All `nbins + 1` X-axis bin edges.
    pub fn edges(&self) -> Vec<f64> {
        self.h1.xaxis.edges()
    }

    /// Fill the bin corresponding to `x` with weight `1.0`.
    pub fn fill(&mut self, x: f64) {
        self.fill_weight(x, 1.0);
    }

    /// Fill the bin corresponding to `x` with `weight`.
    ///
    /// Automatically enables `sumw2` when `weight != 1.0` (matching ROOT's
    /// `TH1::Fill(x, w)`).
    pub fn fill_weight(&mut self, x: f64, weight: f64) {
        let cell = self.h1.xaxis.find_cell(x);
        self.h1.entries += 1.0;

        if self.h1.sumw2.data.is_empty() && weight != 1.0 {
            self.enable_sumw2();
        }
        if !self.h1.sumw2.data.is_empty() {
            self.h1.sumw2.data[cell] += weight * weight;
        }
        self.data.data[cell] += weight;

        let is_flow = cell == 0 || cell > self.nbins();
        // fStatOverflows: 1 = kConsider, 0 = kIgnore, 2 = kNeutral (default false)
        if is_flow && self.h1.stat_overflows != 1 {
            return;
        }
        self.h1.tsumw += weight;
        self.h1.tsumw2 += weight * weight;
        self.h1.tsumwx += weight * x;
        self.h1.tsumwx2 += weight * x * x;
    }

    /// Total number of fill entries.
    pub fn entries(&self) -> f64 {
        self.h1.entries
    }

    /// Set the number of entries.
    pub fn set_entries(&mut self, entries: f64) {
        self.h1.entries = entries;
    }

    /// Total sum of weights (`fTsumw`).
    pub fn tsumw(&self) -> f64 {
        self.h1.tsumw
    }

    /// Total sum of squares of weights (`fTsumw2`).
    pub fn tsumw2(&self) -> f64 {
        self.h1.tsumw2
    }

    /// Total sum of `weight * x` (`fTsumwx`).
    pub fn tsumwx(&self) -> f64 {
        self.h1.tsumwx
    }

    /// Total sum of `weight * x * x` (`fTsumwx2`).
    pub fn tsumwx2(&self) -> f64 {
        self.h1.tsumwx2
    }

    /// Return `(sumw, sumwx, sumwx2)` matching ROOT's `TH1::GetStats`: unbinned
    /// fill-time sums when `tsumw != 0`, or binned center-of-bin moments when
    /// `tsumw == 0` (e.g. populated via `set_bin_content`).
    fn stats_moments(&self) -> (f64, f64, f64) {
        if self.h1.tsumw != 0.0 {
            return (self.h1.tsumw, self.h1.tsumwx, self.h1.tsumwx2);
        }
        let mut sw = 0.0;
        let mut swx = 0.0;
        let mut swx2 = 0.0;
        for (i, &val) in self.values().iter().enumerate() {
            let w = val.abs();
            let x = self.h1.xaxis.bin_center(i);
            sw += w;
            swx += w * x;
            swx2 += w * x * x;
        }
        (sw, swx, swx2)
    }

    /// Mean value along X.
    pub fn mean(&self) -> f64 {
        let (sw, swx, _) = self.stats_moments();
        if sw == 0.0 { 0.0 } else { swx / sw }
    }

    /// Standard deviation (RMS) along X.
    pub fn std_dev(&self) -> f64 {
        let (sw, swx, swx2) = self.stats_moments();
        if sw == 0.0 {
            return 0.0;
        }
        let m = swx / sw;
        (swx2 / sw - m * m).max(0.0).sqrt()
    }

    /// Sum of interior bin contents (excluding underflow and overflow).
    pub fn integral(&self) -> f64 {
        self.values().iter().sum()
    }

    /// Sum of `bin_content * bin_width` over all interior bins (equivalent to
    /// `TH1::Integral("width")`).
    pub fn integral_with_width(&self) -> f64 {
        self.values()
            .iter()
            .enumerate()
            .map(|(i, &v)| v * self.h1.xaxis.bin_width(i))
            .sum()
    }

    /// Drawing option string (`fOption`).
    pub fn option(&self) -> &str {
        &self.h1.option
    }

    /// Set the drawing option string (`fOption`).
    pub fn set_option(&mut self, opt: impl Into<String>) {
        self.h1.option = opt.into();
    }

    /// Write this histogram into the root directory of `file` under its own [`TH1D::name`].
    ///
    /// Convenience wrapper around `file.put(self.name(), self)`. To write under
    /// a different key or path (e.g. `"qc/pt"`), use [`write_as`](Self::write_as)
    /// or [`RootFile::put`](RootFile::put); to write into an existing
    /// [`Directory`](crate::Directory) handle, use
    /// [`Directory::put`](crate::Directory::put).
    pub fn write(&self, file: &mut RootFile) -> crate::Result<()> {
        file.put(self.name(), self)
    }

    /// Write this histogram into `file` under a custom key or path `name`.
    ///
    /// Convenience wrapper around `file.put(name, self)` (missing parent
    /// directories in paths like `"qc/pt"` are created automatically). See
    /// [`RootFile::put`](RootFile::put) and
    /// [`Directory::put`](crate::Directory::put) for the generic API.
    pub fn write_as(&self, file: &mut RootFile, name: &str) -> crate::Result<()> {
        file.put(name, self)
    }

    pub(crate) fn has_labels(&self) -> bool {
        self.h1.xaxis.has_labels() || self.h1.yaxis.has_labels() || self.h1.zaxis.has_labels()
    }
}

impl Named for TH1D {
    fn name(&self) -> &'_ str {
        self.h1.named.name()
    }

    fn title(&self) -> &'_ str {
        self.h1.named.title()
    }
}

impl RVersioner for TH1D {
    fn rversion(&self) -> i16 {
        rvers::H1D
    }
}

impl Unmarshaler for TH1D {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;
        ensure_minimum_supported_version(hdr.vers, 0, self.class())?;
        ensure_maximum_supported_version(hdr.vers, rvers::H1D, self.class())?;

        r.read_object(&mut self.h1)?;
        r.read_object(&mut self.data)?;

        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for TH1D {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.h1)?;
        w.write_object(&self.data)?;
        w.set_header(hdr)
    }
}

factory_fn_register_impl!(TH1D, "TH1D");

#[cfg(test)]
mod tests {
    use super::TH1D;
    use crate::Error;
    use crate::RootFile;
    use crate::rbase::{AttFill, AttLine, AttMarker, Named};
    use crate::rbytes::consts::kByteCountMask;
    use crate::rbytes::rbuffer::RBuffer;
    use crate::rbytes::wbuffer::WBuffer;
    use crate::rbytes::{Marshaler, Unmarshaler};
    use crate::rcont::ArrayD;
    use crate::rcont::list::WriterList;
    use crate::rhist::TAxis;

    #[test]
    fn th1d_fill_and_stats_uniform() {
        let mut h = TH1D::new("h", "Gaussian;x;counts", 4, 0.0, 4.0);
        h.fill(0.5);
        h.fill(1.5);
        h.fill(1.5);
        h.fill(-1.0); // underflow
        h.fill(5.0); // overflow

        assert_eq!(h.nbins(), 4);
        assert_eq!(h.values(), &[1.0, 2.0, 0.0, 0.0]);
        assert_eq!(h.underflow(), 1.0);
        assert_eq!(h.overflow(), 1.0);
        assert_eq!(h.values_with_flow(), &[1.0, 1.0, 2.0, 0.0, 0.0, 1.0]);
        assert_eq!(h.entries(), 5.0);
        assert_eq!(h.integral(), 3.0);
        assert_eq!(h.tsumw(), 3.0);
        assert!((h.mean() - (0.5 + 1.5 + 1.5) / 3.0).abs() < 1e-12);
        assert!(!h.has_sumw2());
        assert!((h.bin_error(1) - 2.0f64.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn th1d_fill_weighted_sumw2() {
        let mut h = TH1D::new("hw", "Weighted", 2, 0.0, 2.0);
        h.fill_weight(0.25, 2.0);
        h.fill_weight(0.75, 3.0);
        h.fill_weight(1.5, 1.5);

        assert!(h.has_sumw2());
        assert_eq!(h.values(), &[5.0, 1.5]);
        assert_eq!(h.sumw2(), Some(&[13.0, 2.25][..]));
        assert!((h.bin_error(0) - 13.0f64.sqrt()).abs() < 1e-12);
        assert!((h.bin_error(1) - 1.5).abs() < 1e-12);
        assert_eq!(h.tsumw(), 6.5);
        assert_eq!(h.tsumw2(), 15.25);
    }

    #[test]
    fn th1d_set_bin_content_and_error() {
        let mut h = TH1D::new("hb", "Manual bins", 3, 0.0, 6.0);
        h.set_bin_content(0, 1.0);
        h.set_bin_content(2, 1.0);
        h.set_bin_error(0, 0.5);
        h.set_bin_error(2, 0.25);

        assert_eq!(h.bin_content(0), 1.0);
        assert_eq!(h.bin_content(1), 0.0);
        assert_eq!(h.bin_content(2), 1.0);
        assert!((h.bin_error(0) - 0.5).abs() < 1e-12);
        assert!((h.bin_error(2) - 0.25).abs() < 1e-12);
        assert_eq!(h.mean(), 3.0);
        assert!((h.std_dev() - 2.0).abs() < 1e-12);
    }

    #[test]
    fn th1d_variable_bins_integral_with_width() {
        let mut h = TH1D::new_variable("hv", "Variable", &[0.0, 1.0, 3.0, 7.0]);
        h.set_bin_content(0, 2.0);
        h.set_bin_content(1, 3.0);
        h.set_bin_content(2, 1.0);
        assert_eq!(h.edges(), vec![0.0, 1.0, 3.0, 7.0]);
        assert_eq!(h.integral(), 6.0);
        // 2*1 + 3*2 + 1*4 = 12
        assert_eq!(h.integral_with_width(), 12.0);
    }

    #[test]
    fn th1d_wbuffer_rbuffer_roundtrip() {
        let mut h = TH1D::new_variable("h_rt", "Title;X;Y", &[0.0, 1.0, 4.0]);
        h.xaxis_mut().set_labels(["binA", "binB"]);
        h.fill_weight(0.5, 2.5);
        h.fill_weight(2.0, 1.5);
        h.set_underflow(7.0);
        h.set_overflow(9.0);
        h.set_option("HIST");

        let mut w = WBuffer::new(0);
        h.marshal(&mut w).unwrap();
        let bytes = w.buffer();

        let mut r = RBuffer::new(&bytes, 0);
        let mut out = TH1D::default();
        out.unmarshal(&mut r).unwrap();
        assert_eq!(r.len(), 0);

        assert_eq!(out.name(), "h_rt");
        assert_eq!(out.title(), "Title;X;Y");
        assert_eq!(out.edges(), vec![0.0, 1.0, 4.0]);
        assert_eq!(out.values_with_flow(), &[7.0, 2.5, 1.5, 9.0]);
        assert_eq!(out.sumw2(), h.sumw2());
        assert_eq!(out.option(), "HIST");
        assert_eq!(
            out.xaxis().labels(),
            Some(&["binA".to_string(), "binB".to_string()][..])
        );
    }

    #[test]
    fn th1_historical_v5_and_v7_unmarshal() {
        for (th1d_vers, th1_vers) in [(1i16, 5i16), (2i16, 7i16)] {
            let mut w = WBuffer::new(0);
            let h1d_beg = w.pos();
            w.write_u32(0).unwrap();
            w.write_i16(th1d_vers).unwrap();

            let h1_beg = w.pos();
            w.write_u32(0).unwrap();
            w.write_i16(th1_vers).unwrap();
            Named::default()
                .with_name("h_old".to_string())
                .with_title("Old".to_string())
                .marshal(&mut w)
                .unwrap();
            AttLine::default().marshal(&mut w).unwrap();
            AttFill::default().marshal(&mut w).unwrap();
            AttMarker::default().marshal(&mut w).unwrap();
            w.write_i32(4).unwrap(); // ncells
            TAxis::new_uniform("xaxis", 2, 0.0, 2.0)
                .marshal(&mut w)
                .unwrap();
            TAxis::new_uniform("yaxis", 1, 0.0, 1.0)
                .marshal(&mut w)
                .unwrap();
            TAxis::new_uniform("zaxis", 1, 0.0, 1.0)
                .marshal(&mut w)
                .unwrap();
            w.write_i16(0).unwrap();
            w.write_i16(1000).unwrap();
            w.write_f64(3.0).unwrap(); // entries
            w.write_f64(3.0).unwrap(); // tsumw
            w.write_f64(3.0).unwrap(); // tsumw2
            w.write_f64(2.5).unwrap(); // tsumwx
            w.write_f64(3.25).unwrap(); // tsumwx2
            w.write_f64(-1111.0).unwrap();
            w.write_f64(-1111.0).unwrap();
            w.write_f64(0.0).unwrap();
            ArrayD::default().marshal(&mut w).unwrap();
            ArrayD::default().marshal(&mut w).unwrap();
            w.write_string("").unwrap();
            WriterList::new().marshal(&mut w).unwrap();
            w.write_i32(0).unwrap(); // fBufferSize
            w.write_u8(0).unwrap(); // no fBuffer
            if th1_vers >= 7 {
                w.write_i32(1).unwrap(); // fBinStatErrOpt
            }
            let h1_bcnt = (w.pos() - h1_beg - 4) | kByteCountMask;
            w.write_in_place(&(h1_bcnt as u32).to_be_bytes(), h1_beg as usize)
                .unwrap();

            ArrayD::new(vec![0.0, 1.0, 2.0, 0.0])
                .marshal(&mut w)
                .unwrap();
            let h1d_bcnt = (w.pos() - h1d_beg - 4) | kByteCountMask;
            w.write_in_place(&(h1d_bcnt as u32).to_be_bytes(), h1d_beg as usize)
                .unwrap();

            let bytes = w.buffer();
            let mut r = RBuffer::new(&bytes, 0);
            let mut out = TH1D::default();
            out.unmarshal(&mut r).unwrap();
            assert_eq!(r.len(), 0);
            assert_eq!(out.name(), "h_old");
            assert_eq!(out.values(), &[1.0, 2.0]);
            assert_eq!(out.h1.bin_stat_err_opt, if th1_vers >= 7 { 1 } else { 0 });
            assert_eq!(out.h1.stat_overflows, 2);
        }
    }

    #[test]
    fn th1d_v1_th1_v3_without_bytecount_unmarshal() {
        let mut w = WBuffer::new(0);
        // TH1D v1 without byte count (as written by Geant4 tools::wroot::TH1D_stream)
        w.write_i16(1).unwrap();
        // TH1 v3 without byte count (no fBufferSize / fBuffer)
        w.write_i16(3).unwrap();
        Named::default()
            .with_name("h_g4".to_string())
            .with_title("G4 Spectrum".to_string())
            .marshal(&mut w)
            .unwrap();
        AttLine::default().marshal(&mut w).unwrap();
        AttFill::default().marshal(&mut w).unwrap();
        AttMarker::default().marshal(&mut w).unwrap();
        w.write_i32(4).unwrap(); // ncells (2 interior + flow)

        for (name, title, nbins, xmin, xmax) in [
            ("xaxis", "E [MeV]", 2, 0.0, 4.0),
            ("yaxis", "Counts", 1, 0.0, 1.0),
            ("zaxis", "", 1, 0.0, 1.0),
        ] {
            let ax_beg = w.pos();
            w.write_u32(0).unwrap();
            w.write_i16(6).unwrap();
            Named::default()
                .with_name(name.to_string())
                .with_title(title.to_string())
                .marshal(&mut w)
                .unwrap();
            crate::rbase::AttAxis::default().marshal(&mut w).unwrap();
            w.write_i32(nbins).unwrap();
            w.write_f64(xmin).unwrap();
            w.write_f64(xmax).unwrap();
            ArrayD::default().marshal(&mut w).unwrap();
            w.write_i32(0).unwrap();
            w.write_i32(0).unwrap();
            w.write_i8(0).unwrap();
            w.write_string("").unwrap();
            let bcnt = (w.pos() - ax_beg - 4) | kByteCountMask;
            w.write_in_place(&(bcnt as u32).to_be_bytes(), ax_beg as usize)
                .unwrap();
        }

        w.write_i16(250).unwrap(); // fBarOffset
        w.write_i16(500).unwrap(); // fBarWidth
        w.write_f64(5.0).unwrap(); // fEntries
        w.write_f64(5.0).unwrap(); // fTsumw
        w.write_f64(7.0).unwrap(); // fTsumw2
        w.write_f64(11.0).unwrap(); // fTsumwx
        w.write_f64(29.0).unwrap(); // fTsumwx2
        w.write_f64(-1111.0).unwrap(); // fMaximum
        w.write_f64(-1111.0).unwrap(); // fMinimum
        w.write_f64(0.0).unwrap(); // fNormFactor
        ArrayD::default().marshal(&mut w).unwrap(); // fContour
        ArrayD::new(vec![1.0, 2.0, 5.0, 4.0])
            .marshal(&mut w)
            .unwrap(); // fSumw2
        w.write_string("").unwrap(); // fOption
        WriterList::new().marshal(&mut w).unwrap(); // fFunctions
        ArrayD::new(vec![1.0, 2.0, 3.0, 2.0])
            .marshal(&mut w)
            .unwrap(); // fArray

        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let mut out = TH1D::default();
        out.unmarshal(&mut r).unwrap();
        assert_eq!(r.len(), 0);
        assert_eq!(out.name(), "h_g4");
        assert_eq!(out.title(), "G4 Spectrum");
        assert_eq!(out.xaxis().title(), "E [MeV]");
        assert_eq!(out.yaxis().title(), "Counts");
        assert_eq!(out.edges(), vec![0.0, 2.0, 4.0]);
        assert_eq!(out.values(), &[2.0, 3.0]);
        assert_eq!(out.underflow(), 1.0);
        assert_eq!(out.overflow(), 2.0);
        assert_eq!(out.sumw2(), Some(&[2.0, 5.0][..]));
        assert_eq!(out.entries(), 5.0);
        assert!((out.mean() - 11.0 / 5.0).abs() < 1e-12);
    }

    #[test]
    fn th1d_rootfile_roundtrip_and_key_mismatch() {
        let dir = std::env::temp_dir().join(format!("oxyroot_th1d_unit_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("th1d.root");

        {
            let mut f = RootFile::create(&path).unwrap();
            let mut h1 = TH1D::new("h1", "First;x;y", 4, -2.0, 2.0);
            h1.fill(-1.5);
            h1.fill(0.5);
            h1.fill_weight(1.5, 2.5);
            h1.write(&mut f).unwrap();

            let mut h2 = TH1D::new("orig", "Second", 2, 0.0, 10.0);
            h2.xaxis_mut().set_labels(["L1", "L2"]);
            h2.fill(2.0);
            h2.write_as(&mut f, "h2_alias").unwrap();

            f.close().unwrap();
        }

        {
            let mut f = RootFile::open(&path).unwrap();
            let h1 = f.get_th1d("h1").unwrap();
            assert_eq!(h1.values(), &[1.0, 0.0, 1.0, 2.5]);
            assert!(h1.has_sumw2());
            assert!((h1.bin_error(3) - 2.5).abs() < 1e-12);

            let h2: TH1D = f.get("h2_alias").unwrap();
            assert_eq!(h2.values(), &[1.0, 0.0]);
            assert_eq!(h2.xaxis().bin_label(0), Some("L1"));
            assert_eq!(h2.xaxis().bin_label(1), Some("L2"));

            let err = match f.get_tree("h1") {
                Ok(_) => panic!("expected KeyClassMismatch when reading TH1D as TTree"),
                Err(e) => e,
            };
            assert!(
                matches!(
                    err,
                    Error::KeyClassMismatch(ref e)
                        if e.key_class == "TH1D" && e.obj_class == "TTree"
                ),
                "unexpected error: {err:?}"
            );
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
