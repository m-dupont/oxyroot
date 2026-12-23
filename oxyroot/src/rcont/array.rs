use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Error, Marshaler, Result, Unmarshaler};
use crate::root::traits::Object;

/// Rust equivalent of ROOT's `TArrayD` (array of `f64`).
///
/// Note that ROOT's `TArrayD::Streamer` writes no class header/version or byte
/// count: only `i32` length `fN` followed by `fN` big-endian `f64` elements.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct ArrayD {
    pub data: Vec<f64>,
}

impl ArrayD {
    /// Construct an `ArrayD` from a `Vec<f64>`.
    pub fn new(data: Vec<f64>) -> Self {
        Self { data }
    }
}

impl Object for ArrayD {
    fn class(&self) -> &'_ str {
        "TArrayD"
    }
}

impl Unmarshaler for ArrayD {
    fn unmarshal(&mut self, r: &mut RBuffer) -> Result<()> {
        let n = r.read_i32()?;
        if n < 0 {
            return Err(Error::Format(format!("rcont: negative TArrayD length {n}")));
        }
        let n = n as usize;
        // Pre-allocate conservatively only up to what remains in the buffer so
        // a corrupt length cannot trigger an OOM allocation before failing.
        let max_possible = (r.len().max(0) as usize) / std::mem::size_of::<f64>();
        if n > max_possible {
            return Err(Error::Format(format!(
                "rcont: TArrayD length {n} exceeds remaining buffer capacity ({max_possible} f64s)"
            )));
        }
        self.data.clear();
        self.data.reserve(n);
        for _ in 0..n {
            self.data.push(r.read_f64()?);
        }
        Ok(())
    }
}

impl Marshaler for ArrayD {
    fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
        let beg = w.pos();
        w.write_i32(self.data.len() as i32)?;
        for &val in &self.data {
            w.write_f64(val)?;
        }
        Ok(w.pos() - beg)
    }
}
