use crate::error::VersionTooHighError;
use crate::factory_all_for_register_impl;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{RVersioner, Unmarshaler, ensure_minimum_supported_version};
use crate::root::traits::Object;
use crate::{Marshaler, rvers};

/// Axis attributes (`TAttAxis`, version 4).
#[derive(Debug, Clone)]
pub(crate) struct AttAxis {
    ndivisions: i32,
    axis_color: i16,
    label_color: i16,
    label_font: i16,
    label_offset: f32,
    label_size: f32,
    tick_length: f32,
    title_offset: f32,
    title_size: f32,
    title_color: i16,
    title_font: i16,
}

impl Default for AttAxis {
    fn default() -> Self {
        AttAxis {
            ndivisions: 510,
            axis_color: 1,
            label_color: 1,
            label_font: 42,
            label_offset: 0.005,
            label_size: 0.035,
            tick_length: 0.03,
            title_offset: 1.0,
            title_size: 0.035,
            title_color: 1,
            title_font: 42,
        }
    }
}

impl Unmarshaler for AttAxis {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_minimum_supported_version(hdr.vers, 0, self.class())?;
        if hdr.vers > rvers::ATT_AXIS {
            return Err(crate::rbytes::Error::VersionTooHigh(Box::new(
                VersionTooHighError {
                    class: self.class().into(),
                    version_read: hdr.vers,
                    max_expected: rvers::ATT_AXIS,
                },
            )));
        }

        self.ndivisions = r.read_i32()?;
        self.axis_color = r.read_i16()?;
        self.label_color = r.read_i16()?;
        self.label_font = r.read_i16()?;
        self.label_offset = r.read_f32()?;
        self.label_size = r.read_f32()?;
        self.tick_length = r.read_f32()?;
        self.title_offset = r.read_f32()?;

        if hdr.vers >= 2 {
            self.title_size = r.read_f32()?;
        } else {
            self.title_size = self.label_size;
        }

        if hdr.vers >= 3 {
            self.title_color = r.read_i16()?;
            self.title_font = r.read_i16()?;
        }

        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for AttAxis {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_i32(self.ndivisions)?;
        w.write_i16(self.axis_color)?;
        w.write_i16(self.label_color)?;
        w.write_i16(self.label_font)?;
        w.write_f32(self.label_offset)?;
        w.write_f32(self.label_size)?;
        w.write_f32(self.tick_length)?;
        w.write_f32(self.title_offset)?;
        w.write_f32(self.title_size)?;
        w.write_i16(self.title_color)?;
        w.write_i16(self.title_font)?;
        w.set_header(hdr)
    }
}

impl RVersioner for AttAxis {
    fn rversion(&self) -> i16 {
        rvers::ATT_AXIS
    }
}

factory_all_for_register_impl!(AttAxis, "TAttAxis");
