use std::sync::atomic::Ordering;

use crate::rbase;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{
    Marshaler, RVersioner, Unmarshaler, ensure_maximum_supported_version,
    ensure_minimum_supported_version,
};
use crate::rcont::ArrayD;
use crate::rcont::list::{ReaderHashList, ReaderList, WriterHashList};
use crate::rdict::streamers::db::ID;
use crate::root::traits::{Named, Object};
use crate::{factory_fn_register_impl, rvers};

/// Axis descriptor (`TAxis`), supporting uniform and variable binning as well
/// as optional bin labels.
#[derive(Debug, Clone)]
pub struct TAxis {
    named: rbase::Named,
    attaxis: rbase::AttAxis,
    nbins: i32,
    xmin: f64,
    xmax: f64,
    xbins: ArrayD,
    first: i32,
    last: i32,
    bits2: u16,
    time_display: bool,
    time_format: String,
    labels: Option<Vec<String>>,
}

impl Default for TAxis {
    fn default() -> Self {
        Self::new_uniform("xaxis", 1, 0.0, 1.0)
    }
}

impl TAxis {
    pub(crate) fn new_uniform(name: &str, nbins: usize, xmin: f64, xmax: f64) -> Self {
        assert!(nbins > 0, "TAxis::new_uniform: nbins must be > 0");
        assert!(
            xmin.is_finite() && xmax.is_finite() && xmin < xmax,
            "TAxis::new_uniform: expected finite xmin < xmax, got [{xmin}, {xmax}]"
        );
        Self {
            named: rbase::Named::default().with_name(name.to_string()),
            attaxis: rbase::AttAxis::default(),
            nbins: nbins as i32,
            xmin,
            xmax,
            xbins: ArrayD::default(),
            first: 0,
            last: 0,
            bits2: 0,
            time_display: false,
            time_format: String::new(),
            labels: None,
        }
    }

    pub(crate) fn new_variable(name: &str, edges: &[f64]) -> Self {
        assert!(
            edges.len() >= 2,
            "TAxis::new_variable: at least 2 bin edges are required"
        );
        for w in edges.windows(2) {
            assert!(
                w[0].is_finite() && w[1].is_finite() && w[0] < w[1],
                "TAxis::new_variable: bin edges must be finite and strictly increasing"
            );
        }
        // The `edges.len() >= 2` assert above guarantees the slice pattern
        // matches, so the `unreachable` arm is never taken.
        let [first, .., last] = edges else {
            unreachable!("edges.len() >= 2 asserted above");
        };
        let nbins = (edges.len() - 1) as i32;
        Self {
            named: rbase::Named::default().with_name(name.to_string()),
            attaxis: rbase::AttAxis::default(),
            nbins,
            xmin: *first,
            xmax: *last,
            xbins: ArrayD::new(edges.to_vec()),
            first: 0,
            last: 0,
            bits2: 0,
            time_display: false,
            time_format: String::new(),
            labels: None,
        }
    }

    /// Axis name (e.g. `"xaxis"`).
    pub fn name(&self) -> &str {
        self.named.name()
    }

    /// Axis title.
    pub fn title(&self) -> &str {
        self.named.title()
    }

    /// Set the axis title.
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.named.title = title.into();
    }

    /// Number of interior bins along this axis.
    pub fn nbins(&self) -> usize {
        self.nbins.max(0) as usize
    }

    /// Low edge of the first bin.
    pub fn xmin(&self) -> f64 {
        self.xmin
    }

    /// Upper edge of the last bin.
    pub fn xmax(&self) -> f64 {
        self.xmax
    }

    /// Whether this axis uses variable bin widths (`fXbins` is populated).
    pub fn is_variable(&self) -> bool {
        !self.xbins.data.is_empty()
    }

    /// Return all `nbins + 1` bin edges.
    pub fn edges(&self) -> Vec<f64> {
        let n = self.nbins();
        if !self.xbins.data.is_empty() {
            return self.xbins.data.clone();
        }
        if n == 0 {
            return Vec::new();
        }
        let width = (self.xmax - self.xmin) / (n as f64);
        let mut out = Vec::with_capacity(n + 1);
        for i in 0..n {
            out.push(self.xmin + (i as f64) * width);
        }
        out.push(self.xmax);
        out
    }

    /// Low edge of 0-based interior bin `bin` (`0..nbins`).
    pub fn bin_low_edge(&self, bin: usize) -> f64 {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        if !self.xbins.data.is_empty() {
            return self.xbins.data[bin];
        }
        if bin == 0 {
            self.xmin
        } else {
            self.xmin + (bin as f64) * (self.xmax - self.xmin) / (n as f64)
        }
    }

    /// Upper edge of 0-based interior bin `bin` (`0..nbins`).
    pub fn bin_up_edge(&self, bin: usize) -> f64 {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        if !self.xbins.data.is_empty() {
            return self.xbins.data[bin + 1];
        }
        if bin + 1 == n {
            self.xmax
        } else {
            self.xmin + ((bin + 1) as f64) * (self.xmax - self.xmin) / (n as f64)
        }
    }

    /// Width of 0-based interior bin `bin` (`0..nbins`).
    pub fn bin_width(&self, bin: usize) -> f64 {
        self.bin_up_edge(bin) - self.bin_low_edge(bin)
    }

    /// Center of 0-based interior bin `bin` (`0..nbins`).
    pub fn bin_center(&self, bin: usize) -> f64 {
        0.5 * (self.bin_low_edge(bin) + self.bin_up_edge(bin))
    }

    /// Return the 0-based interior bin index containing `x`, or `None` if `x`
    /// falls into underflow (`x < xmin`), overflow (`x >= xmax`), or is `NaN`.
    pub fn find_bin(&self, x: f64) -> Option<usize> {
        let cell = self.find_cell(x);
        let n = self.nbins();
        if cell == 0 || cell > n {
            None
        } else {
            Some(cell - 1)
        }
    }

    /// ROOT 1-based cell index (`0` = underflow, `1..=nbins` = interior,
    /// `nbins + 1` = overflow).
    pub(crate) fn find_cell(&self, x: f64) -> usize {
        let n = self.nbins();
        if n == 0 || x.is_nan() || x < self.xmin {
            return 0;
        }
        if x >= self.xmax {
            return n + 1;
        }
        if !self.xbins.data.is_empty() {
            let idx = self.xbins.data.partition_point(|&edge| edge <= x);
            return idx.clamp(1, n);
        }
        let bin = ((n as f64) * (x - self.xmin) / (self.xmax - self.xmin)).floor() as usize;
        bin.min(n - 1) + 1
    }

    /// Return bin labels if any have been defined on this axis.
    pub fn labels(&self) -> Option<&[String]> {
        self.labels.as_deref()
    }

    /// Return the label for 0-based interior bin `bin`, if present and non-empty.
    pub fn bin_label(&self, bin: usize) -> Option<&str> {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        self.labels
            .as_ref()
            .and_then(|v| v.get(bin))
            .filter(|s| !s.is_empty())
            .map(String::as_str)
    }

    /// Set the label for 0-based interior bin `bin` (`0..nbins`).
    pub fn set_bin_label(&mut self, bin: usize, label: impl Into<String>) {
        let n = self.nbins();
        assert!(bin < n, "bin index {bin} out of bounds for nbins={n}");
        let labels = self.labels.get_or_insert_with(|| vec![String::new(); n]);
        if labels.len() < n {
            labels.resize(n, String::new());
        }
        labels[bin] = label.into();
        if labels.iter().all(|s| !s.is_empty()) {
            // ROOT's TAxis::kAlphanumeric (bit 0) | kCanExtend (bit 1).
            self.bits2 |= 0x3;
        }
    }

    /// Set labels for all interior bins (must have length `nbins`).
    pub fn set_labels<I, S>(&mut self, labels: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let n = self.nbins();
        let collected: Vec<String> = labels.into_iter().map(Into::into).collect();
        assert_eq!(
            collected.len(),
            n,
            "TAxis::set_labels: expected {} labels, got {}",
            n,
            collected.len()
        );
        if collected.iter().all(|s| !s.is_empty()) {
            self.bits2 |= 0x3;
        }
        self.labels = Some(collected);
    }

    pub(crate) fn has_labels(&self) -> bool {
        self.labels
            .as_ref()
            .is_some_and(|v| v.iter().any(|s| !s.is_empty()))
    }

    /// First bin to display (ROOT `fFirst`).
    pub fn first(&self) -> i32 {
        self.first
    }

    /// Last bin to display (ROOT `fLast`).
    pub fn last(&self) -> i32 {
        self.last
    }

    /// Whether time display is enabled on this axis.
    pub fn time_display(&self) -> bool {
        self.time_display
    }

    /// Time format string (`fTimeFormat`).
    pub fn time_format(&self) -> &str {
        &self.time_format
    }
}

impl Named for TAxis {
    fn name(&self) -> &'_ str {
        self.named.name()
    }

    fn title(&self) -> &'_ str {
        self.named.title()
    }
}

impl RVersioner for TAxis {
    fn rversion(&self) -> i16 {
        rvers::AXIS
    }
}

impl Unmarshaler for TAxis {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;
        ensure_minimum_supported_version(hdr.vers, 5, self.class())?;
        ensure_maximum_supported_version(hdr.vers, rvers::AXIS, self.class())?;

        r.read_object(&mut self.named)?;
        r.read_object(&mut self.attaxis)?;
        self.nbins = r.read_i32()?;
        self.xmin = r.read_f64()?;
        self.xmax = r.read_f64()?;
        r.read_object(&mut self.xbins)?;
        self.first = r.read_i32()?;
        self.last = r.read_i32()?;

        if hdr.vers >= 9 {
            self.bits2 = r.read_u16()?;
        } else {
            self.bits2 = 0;
        }

        self.time_display = r.read_bool()?;
        self.time_format = r.read_string()?.to_string();

        let has_more_in_record = hdr.has_more_bytes(r.pos());
        self.labels = None;
        if has_more_in_record {
            let labels_obj = r.read_object_any_or_skip()?;
            if let Some(obj) = labels_obj {
                let n = self.nbins();
                let mut raw_labels: Vec<(usize, String)> = Vec::new();
                match obj.class() {
                    "THashList" => {
                        if let Ok(mut hlist) = obj.downcast::<ReaderHashList>() {
                            while !hlist.is_empty() {
                                if let Ok(s) = hlist.remove(0).downcast::<rbase::TObjString>() {
                                    raw_labels.push((s.id() as usize, s.as_str().to_string()));
                                }
                            }
                        }
                    }
                    "TList" => {
                        if let Ok(mut list) = obj.downcast::<ReaderList>() {
                            while !list.is_empty() {
                                if let Ok(s) = list.remove(0).downcast::<rbase::TObjString>() {
                                    raw_labels.push((s.id() as usize, s.as_str().to_string()));
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if !raw_labels.is_empty() && n > 0 {
                    let mut vec = vec![String::new(); n];
                    for (idx, (uid, label)) in raw_labels.into_iter().enumerate() {
                        if uid >= 1 && uid <= n {
                            vec[uid - 1] = label;
                        } else if uid == 0 && idx < n && vec[idx].is_empty() {
                            vec[idx] = label;
                        }
                    }
                    self.labels = Some(vec);
                }
            }
        }

        if hdr.vers >= 10 {
            r.skip_object_any()?;
        }

        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for TAxis {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.named)?;
        w.write_object(&self.attaxis)?;
        w.write_i32(self.nbins)?;
        w.write_f64(self.xmin)?;
        w.write_f64(self.xmax)?;
        w.write_object(&self.xbins)?;
        w.write_i32(self.first)?;
        w.write_i32(self.last)?;
        w.write_u16(self.bits2)?;
        w.write_i8(if self.time_display { 1 } else { 0 })?;
        w.write_string(&self.time_format)?;

        if let Some(labels) = &self.labels {
            let mut hlist = WriterHashList::new();
            let mut count = 0usize;
            for (i, s) in labels.iter().enumerate() {
                if s.is_empty() {
                    continue;
                }
                let item = rbase::TObjString::new(s.as_str()).with_id((i + 1) as u32);
                let key = RefKey::Id(ID.fetch_add(1, Ordering::SeqCst));
                hlist.push(Box::new(item), key);
                count += 1;
            }
            if count == 0 {
                w.write_u32(0)?;
            } else {
                let list_key = RefKey::Id(ID.fetch_add(1, Ordering::SeqCst));
                w.write_object_any(&hlist, list_key)?;
            }
        } else {
            w.write_u32(0)?;
        }

        // fModLabs (null TList* pointer)
        w.write_u32(0)?;

        w.set_header(hdr)
    }
}

factory_fn_register_impl!(TAxis, "TAxis");

#[cfg(test)]
mod tests {
    use super::TAxis;
    use crate::rbase::{AttAxis, Named};
    use crate::rbytes::consts::kByteCountMask;
    use crate::rbytes::rbuffer::RBuffer;
    use crate::rbytes::wbuffer::WBuffer;
    use crate::rbytes::{Marshaler, Unmarshaler};
    use crate::rcont::ArrayD;

    #[test]
    fn uniform_axis_geometry_and_find_bin() {
        let ax = TAxis::new_uniform("xaxis", 4, 0.0, 8.0);
        assert_eq!(ax.nbins(), 4);
        assert!(!ax.is_variable());
        assert_eq!(ax.edges(), vec![0.0, 2.0, 4.0, 6.0, 8.0]);
        assert_eq!(ax.bin_low_edge(0), 0.0);
        assert_eq!(ax.bin_up_edge(0), 2.0);
        assert_eq!(ax.bin_center(1), 3.0);
        assert_eq!(ax.bin_width(2), 2.0);

        assert_eq!(ax.find_bin(-0.1), None);
        assert_eq!(ax.find_bin(0.0), Some(0));
        assert_eq!(ax.find_bin(1.999), Some(0));
        assert_eq!(ax.find_bin(2.0), Some(1));
        assert_eq!(ax.find_bin(7.999), Some(3));
        assert_eq!(ax.find_bin(8.0), None);
        assert_eq!(ax.find_bin(f64::NAN), None);
        assert_eq!(ax.find_cell(-1.0), 0);
        assert_eq!(ax.find_cell(8.0), 5);
    }

    #[test]
    #[should_panic(expected = "at least 2 bin edges are required")]
    fn variable_axis_rejects_single_edge() {
        let _ = TAxis::new_variable("xaxis", &[1.0]);
    }

    #[test]
    #[should_panic(expected = "at least 2 bin edges are required")]
    fn variable_axis_rejects_no_edges() {
        let _ = TAxis::new_variable("xaxis", &[]);
    }

    #[test]
    fn variable_axis_geometry_and_find_bin() {
        let edges = [0.0, 1.0, 3.0, 10.0];
        let ax = TAxis::new_variable("xaxis", &edges);
        assert_eq!(ax.nbins(), 3);
        assert!(ax.is_variable());
        assert_eq!(ax.edges(), edges);
        assert_eq!(ax.bin_low_edge(1), 1.0);
        assert_eq!(ax.bin_up_edge(1), 3.0);
        assert_eq!(ax.bin_width(2), 7.0);
        assert_eq!(ax.bin_center(2), 6.5);

        assert_eq!(ax.find_bin(-0.5), None);
        assert_eq!(ax.find_bin(0.0), Some(0));
        assert_eq!(ax.find_bin(0.99), Some(0));
        assert_eq!(ax.find_bin(1.0), Some(1));
        assert_eq!(ax.find_bin(3.0), Some(2));
        assert_eq!(ax.find_bin(10.0), None);
    }

    #[test]
    fn axis_labels_roundtrip() {
        let mut ax = TAxis::new_uniform("xaxis", 3, 0.0, 3.0);
        ax.set_title("category");
        ax.set_bin_label(0, "alpha");
        ax.set_bin_label(1, "beta");
        ax.set_bin_label(2, "gamma");
        assert_eq!(ax.bin_label(0), Some("alpha"));
        assert_eq!(ax.bin_label(2), Some("gamma"));

        let mut w = WBuffer::new(0);
        ax.marshal(&mut w).unwrap();
        let bytes = w.buffer();

        let mut r = RBuffer::new(&bytes, 0);
        let mut out = TAxis::default();
        out.unmarshal(&mut r).unwrap();
        assert_eq!(out.nbins(), 3);
        assert_eq!(out.title(), "category");
        assert_eq!(
            out.labels(),
            Some(&["alpha".to_string(), "beta".to_string(), "gamma".to_string()][..])
        );
    }

    #[test]
    fn axis_historical_v6_and_v9_unmarshal() {
        for vers in [6i16, 9i16] {
            let mut w = WBuffer::new(0);
            let beg = w.pos();
            w.write_u32(0).unwrap();
            w.write_i16(vers).unwrap();
            Named::default()
                .with_name("xaxis".to_string())
                .with_title("X".to_string())
                .marshal(&mut w)
                .unwrap();
            AttAxis::default().marshal(&mut w).unwrap();
            w.write_i32(5).unwrap();
            w.write_f64(-2.0).unwrap();
            w.write_f64(3.0).unwrap();
            ArrayD::default().marshal(&mut w).unwrap();
            w.write_i32(0).unwrap();
            w.write_i32(0).unwrap();
            if vers >= 9 {
                w.write_u16(0x3).unwrap();
            }
            w.write_i8(0).unwrap();
            w.write_string("").unwrap();
            w.write_u32(0).unwrap(); // fLabels
            // v6 and v9 have no fModLabs
            let bcnt = (w.pos() - beg - 4) | kByteCountMask;
            w.write_in_place(&(bcnt as u32).to_be_bytes(), beg as usize)
                .unwrap();

            let bytes = w.buffer();
            let mut r = RBuffer::new(&bytes, 0);
            let mut ax = TAxis::default();
            ax.unmarshal(&mut r).unwrap();
            assert_eq!(ax.nbins(), 5);
            assert_eq!(ax.xmin(), -2.0);
            assert_eq!(ax.xmax(), 3.0);
            assert_eq!(ax.title(), "X");
            assert_eq!(ax.bits2, if vers >= 9 { 0x3 } else { 0 });
            assert_eq!(r.len(), 0);
        }
    }

    #[test]
    fn axis_v6_without_flabels_unmarshal() {
        let mut w = WBuffer::new(0);
        let beg = w.pos();
        w.write_u32(0).unwrap();
        w.write_i16(6).unwrap();
        Named::default()
            .with_name("xaxis".to_string())
            .with_title("Energy [MeV]".to_string())
            .marshal(&mut w)
            .unwrap();
        AttAxis::default().marshal(&mut w).unwrap();
        w.write_i32(3).unwrap();
        w.write_f64(0.0).unwrap();
        w.write_f64(6.0).unwrap();
        ArrayD::new(vec![0.0, 1.0, 3.0, 6.0])
            .marshal(&mut w)
            .unwrap();
        w.write_i32(0).unwrap();
        w.write_i32(0).unwrap();
        w.write_i8(0).unwrap(); // TimeDisplay
        w.write_string("").unwrap(); // TimeFormat
        // Record ends immediately (Geant4 tools::wroot::axis_stream omits fLabels)
        let bcnt = (w.pos() - beg - 4) | kByteCountMask;
        w.write_in_place(&(bcnt as u32).to_be_bytes(), beg as usize)
            .unwrap();

        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let mut ax = TAxis::default();
        ax.unmarshal(&mut r).unwrap();
        assert_eq!(ax.nbins(), 3);
        assert_eq!(ax.title(), "Energy [MeV]");
        assert_eq!(ax.edges(), vec![0.0, 1.0, 3.0, 6.0]);
        assert!(ax.labels().is_none());
        assert_eq!(r.len(), 0);
    }
}
