use crate::rbytes::Result;

use super::WBuffer;

impl WBuffer {
    #[inline]
    pub(crate) fn write_array_u8(&mut self, p0: &[u8]) -> Result<()> {
        self.w.write_array_u8(p0)
    }

    #[inline]
    pub(crate) fn write_i32(&mut self, p0: i32) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_i64(&mut self, p0: i64) -> Result<()> {
        let p0 = p0 as u64;
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_u32(&mut self, p0: u32) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_u64(&mut self, p0: u64) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_f32(&mut self, p0: f32) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_f64(&mut self, p0: f64) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_i16(&mut self, p0: i16) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_u16(&mut self, p0: u16) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_u8(&mut self, p0: u8) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_i8(&mut self, p0: i8) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    #[inline]
    pub(crate) fn write_bool(&mut self, p0: bool) -> Result<()> {
        self.w.write_array_u8(&(p0 as u8).to_be_bytes())
    }

    pub(crate) fn write_array_i64(&mut self, p0: &[i64]) -> Result<()> {
        for v in p0 {
            self.write_i64(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_i32(&mut self, p0: &[i32]) -> Result<()> {
        for v in p0 {
            self.write_i32(*v)?;
        }
        Ok(())
    }
}
