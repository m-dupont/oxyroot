use log::trace;

use crate::rbytes::Marshaler;
use crate::rbytes::wbuffer::WBuffer;
use crate::riofs::consts::kStartBigFile;
use crate::riofs::file::root::RootFile;
use crate::riofs::key::Key;
use crate::riofs::{Error, Result};

impl RootFile {
    pub(crate) fn write_free_segments(&mut self) -> Result<()> {
        trace!(";RootFile.write_free_segments.call:{}", true);
        if self.header.seek_free != 0 {
            return Err(Error::Format(format!(
                "overwriting the free-segment record (seek_free = {}) is not supported",
                self.header.seek_free
            )));
        }

        let mut nbytes = 0;
        for span in self.spans.vec() {
            nbytes += span.size_of();
        }
        trace!(";RootFile.write_free_segments.nbytes:{}", nbytes);

        let mut key = Key::new(
            self.dir.dir().named().name.clone(),
            self.dir.dir().named().title.clone(),
            "TFile".to_string(),
            nbytes,
            self,
        )?;

        if key.seek_key() == 0 {
            return Err(Error::Format(
                "free-segment key must have a non-zero seek position".to_string(),
            ));
        }

        if !self.is_big_file() && self.end() > kStartBigFile {
            return Err(Error::Format(format!(
                "file end ({}) exceeds kStartBigFile ({}) but the file is not a big file",
                self.end(),
                kStartBigFile
            )));
        }

        let nbytes = key.obj_len();
        let mut buf = WBuffer::new(0);

        for span in self.spans.vec() {
            span.marshal(&mut buf)?;
        }

        if buf.pos() != i64::from(nbytes) {
            return Err(Error::Format(format!(
                "free-segment buffer length mismatch: marshalled {} bytes, expected {}",
                buf.pos(),
                nbytes
            )));
        }

        self.header.n_bytes_free = key.n_bytes();
        self.header.seek_free = key.seek_key();
        key.set_buffer(buf.buffer(), false);
        key.write_to_file(self.writer()?)?;

        Ok(())
    }
}
