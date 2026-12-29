use log::trace;

use crate::rbytes::Marshaler;
use crate::rbytes::wbuffer::WBuffer;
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

        let name = self.dir.dir().named().name.clone();
        let title = self.dir.dir().named().title.clone();
        let est_nbytes: i32 = self.spans.vec().iter().map(|s| s.size_of()).sum();
        let est_key_len = Key::estimated_key_len(&name, &title, "TFile", true);
        if self.is_big_file()
            || self
                .end()
                .saturating_add(i64::from(est_key_len + est_nbytes + 8))
                > self.big_file_threshold()
        {
            self.promote_trailing_free_span()?;
        }

        let mut nbytes = 0;
        for span in self.spans.vec() {
            nbytes += span.size_of();
        }
        trace!(";RootFile.write_free_segments.nbytes:{}", nbytes);

        let mut key = Key::new(name, title, "TFile".to_string(), nbytes, self)?;

        if key.seek_key() == 0 {
            return Err(Error::Format(
                "free-segment key must have a non-zero seek position".to_string(),
            ));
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
