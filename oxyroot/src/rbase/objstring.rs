use crate::error::VersionTooHighError;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{RVersioner, Unmarshaler};
use crate::root::traits::Object;
use crate::{Marshaler, factory_all_for_register_impl};
use crate::{rbase, rvers};

#[derive(Default, Debug, Clone)]
pub struct TObjString {
    obj: rbase::Object,
    str: String,
}

impl TObjString {
    /// Construct a new `TObjString` wrapping the given string.
    pub fn new(s: impl Into<String>) -> Self {
        Self {
            obj: rbase::Object::default(),
            str: s.into(),
        }
    }

    pub(crate) fn with_id(mut self, id: u32) -> Self {
        self.obj.set_id(id);
        self
    }

    /// Return the underlying string slice.
    pub fn as_str(&self) -> &str {
        &self.str
    }

    pub(crate) fn id(&self) -> u32 {
        self.obj.id()
    }
}

impl std::fmt::Display for TObjString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.str)
    }
}

impl Marshaler for TObjString {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.obj)?;
        w.write_string(&self.str)?;
        w.set_header(hdr)
    }
}
factory_all_for_register_impl!(TObjString, "TObjString", rvers::OBJ_STRING);
//
// impl RVersioner for ObjString {
//     fn rversion() -> i16 {
//         rvers::OBJ_STRING
//     }
// }

impl Unmarshaler for TObjString {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        if hdr.vers > rvers::OBJ_STRING {
            return Err(crate::rbytes::Error::VersionTooHigh(Box::new(
                VersionTooHighError {
                    class: self.class().into(),
                    version_read: hdr.vers,
                    max_expected: Self::rversion(self),
                },
            )));
        }

        r.read_object(&mut self.obj)?;
        self.str = r.read_string()?.to_string();

        r.check_header(&hdr)?;
        Ok(())
    }
}
