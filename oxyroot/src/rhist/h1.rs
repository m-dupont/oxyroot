use crate::rbase;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{
    Marshaler, RVersioner, Unmarshaler, ensure_maximum_supported_version,
    ensure_minimum_supported_version,
};
use crate::rcont::ArrayD;
use crate::rcont::list::{ReaderList, WriterList};
use crate::rhist::axis::TAxis;
use crate::root::traits::Object;
use crate::rvers;

/// Base struct corresponding to ROOT's `TH1` (version 8).
#[derive(Debug, Clone)]
pub(crate) struct H1 {
    pub(crate) named: rbase::Named,
    pub(crate) attline: rbase::AttLine,
    pub(crate) attfill: rbase::AttFill,
    pub(crate) attmarker: rbase::AttMarker,
    pub(crate) ncells: i32,
    pub(crate) xaxis: TAxis,
    pub(crate) yaxis: TAxis,
    pub(crate) zaxis: TAxis,
    pub(crate) bar_offset: i16,
    pub(crate) bar_width: i16,
    pub(crate) entries: f64,
    pub(crate) tsumw: f64,
    pub(crate) tsumw2: f64,
    pub(crate) tsumwx: f64,
    pub(crate) tsumwx2: f64,
    pub(crate) maximum: f64,
    pub(crate) minimum: f64,
    pub(crate) norm_factor: f64,
    pub(crate) contour: ArrayD,
    pub(crate) sumw2: ArrayD,
    pub(crate) option: String,
    pub(crate) buffer: Vec<f64>,
    pub(crate) bin_stat_err_opt: i32,
    pub(crate) stat_overflows: i32,
}

impl Default for H1 {
    fn default() -> Self {
        Self {
            named: rbase::Named::default(),
            attline: rbase::AttLine::default(),
            attfill: rbase::AttFill::default(),
            attmarker: rbase::AttMarker::default(),
            ncells: 3,
            xaxis: TAxis::new_uniform("xaxis", 1, 0.0, 1.0),
            yaxis: TAxis::new_uniform("yaxis", 1, 0.0, 1.0),
            zaxis: TAxis::new_uniform("zaxis", 1, 0.0, 1.0),
            bar_offset: 0,
            bar_width: 1000,
            entries: 0.0,
            tsumw: 0.0,
            tsumw2: 0.0,
            tsumwx: 0.0,
            tsumwx2: 0.0,
            maximum: -1111.0,
            minimum: -1111.0,
            norm_factor: 0.0,
            contour: ArrayD::default(),
            sumw2: ArrayD::default(),
            option: String::new(),
            buffer: Vec::new(),
            bin_stat_err_opt: 0,
            stat_overflows: 2,
        }
    }
}

impl Object for H1 {
    fn class(&self) -> &'_ str {
        "TH1"
    }
}

impl RVersioner for H1 {
    fn rversion(&self) -> i16 {
        rvers::H1
    }
}

impl Unmarshaler for H1 {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;
        ensure_minimum_supported_version(hdr.vers, 2, self.class())?;
        ensure_maximum_supported_version(hdr.vers, rvers::H1, self.class())?;

        r.read_object(&mut self.named)?;
        r.read_object(&mut self.attline)?;
        r.read_object(&mut self.attfill)?;
        r.read_object(&mut self.attmarker)?;

        self.ncells = r.read_i32()?;
        r.read_object(&mut self.xaxis)?;
        r.read_object(&mut self.yaxis)?;
        r.read_object(&mut self.zaxis)?;

        self.bar_offset = r.read_i16()?;
        self.bar_width = r.read_i16()?;
        self.entries = r.read_f64()?;
        self.tsumw = r.read_f64()?;
        self.tsumw2 = r.read_f64()?;
        self.tsumwx = r.read_f64()?;
        self.tsumwx2 = r.read_f64()?;
        self.maximum = r.read_f64()?;
        self.minimum = r.read_f64()?;
        self.norm_factor = r.read_f64()?;

        r.read_object(&mut self.contour)?;
        r.read_object(&mut self.sumw2)?;
        self.option = r.read_string()?.to_string();

        // fFunctions is an inline TList (streamer type kObjectp), possibly
        // containing classes such as TF1 or TPaveStats not registered in
        // FACTORY.
        let mut funcs = ReaderList::new();
        funcs.unmarshal_tolerant(r)?;

        self.buffer.clear();
        if hdr.vers >= 4 {
            let buf_size = r.read_i32()?;
            let has_buf = r.read_u8()?;
            if has_buf != 0 && buf_size > 0 {
                let n = buf_size as usize;
                let max_possible = (r.len() as usize) / std::mem::size_of::<f64>();
                if n > max_possible {
                    return Err(crate::rbytes::Error::Format(format!(
                        "rhist: TH1 fBufferSize {n} exceeds remaining buffer capacity"
                    )));
                }
                self.buffer.reserve(n);
                for _ in 0..n {
                    self.buffer.push(r.read_f64()?);
                }
            }
        }

        if hdr.vers >= 7 {
            self.bin_stat_err_opt = r.read_i32()?;
        } else {
            self.bin_stat_err_opt = 0;
        }

        if hdr.vers >= 8 {
            self.stat_overflows = r.read_i32()?;
        } else {
            self.stat_overflows = 2;
        }

        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for H1 {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.named)?;
        w.write_object(&self.attline)?;
        w.write_object(&self.attfill)?;
        w.write_object(&self.attmarker)?;

        w.write_i32(self.ncells)?;
        w.write_object(&self.xaxis)?;
        w.write_object(&self.yaxis)?;
        w.write_object(&self.zaxis)?;

        w.write_i16(self.bar_offset)?;
        w.write_i16(self.bar_width)?;
        w.write_f64(self.entries)?;
        w.write_f64(self.tsumw)?;
        w.write_f64(self.tsumw2)?;
        w.write_f64(self.tsumwx)?;
        w.write_f64(self.tsumwx2)?;
        w.write_f64(self.maximum)?;
        w.write_f64(self.minimum)?;
        w.write_f64(self.norm_factor)?;

        w.write_object(&self.contour)?;
        w.write_object(&self.sumw2)?;
        w.write_string(&self.option)?;

        let funcs = WriterList::new();
        funcs.marshal(w)?;

        w.write_i32(self.buffer.len() as i32)?;
        if self.buffer.is_empty() {
            w.write_u8(0)?;
        } else {
            w.write_u8(1)?;
            for &v in &self.buffer {
                w.write_f64(v)?;
            }
        }

        w.write_i32(self.bin_stat_err_opt)?;
        w.write_i32(self.stat_overflows)?;

        w.set_header(hdr)
    }
}
