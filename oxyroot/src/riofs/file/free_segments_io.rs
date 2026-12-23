use log::{debug, trace};

use crate::rbytes::rbuffer::RBuffer;
use crate::rcont::list::ReaderList;
use crate::rdict::StreamerInfo;
use crate::riofs::blocks::FreeSegments;
use crate::riofs::file::root::RootFile;
use crate::riofs::key::Key;
use crate::riofs::{Error, Result};

impl RootFile {
    pub(crate) fn read_free_segments(&mut self) -> Result<()> {
        trace!("read_free_segments");
        let buf = self.read_at(
            self.header.seek_free as u64,
            self.header.n_bytes_free as u64,
        )?;
        if buf.len() != self.header.n_bytes_free as usize {
            return Err(Error::Format(format!(
                "cannot read amount of bytes from file: requested {}, read {}",
                self.header.n_bytes_free,
                buf.len()
            )));
        }

        let mut r = RBuffer::new(&buf, 0);
        let key = r.read_object_into::<Key>()?;
        debug!("key = {:?}", key);

        let mut reader = self.reader()?.clone();

        let buf = key.bytes(&mut reader, None)?;
        trace!("buf = {:?}", buf);

        let mut rbuf = RBuffer::new(&buf, 0);
        trace!("rbuf len = {}", rbuf.len());

        while !rbuf.is_empty() {
            let span = rbuf.read_object_into::<FreeSegments>()?;

            self.spans.append(span);
        }

        Ok(())
    }

    pub(crate) fn read_streamer_info(&mut self) -> Result<()> {
        if self.header.seek_info <= 0 || self.header.seek_info >= self.end() {
            return Err(Error::Format(format!(
                "invalid pointer to streamer info: seek {}, allowed range (0, {})",
                self.header.seek_info,
                self.end()
            )));
        }

        let buf = self.read_at(
            self.header.seek_info as u64,
            self.header.n_bytes_info as u64,
        )?;

        if buf.len() != self.header.n_bytes_info as usize {
            return Err(Error::Format(format!(
                "cannot read amount of bytes from file: requested {}, read {}",
                self.header.n_bytes_info,
                buf.len()
            )));
        }

        let si_key = RBuffer::new(&buf, 0).read_object_into::<Key>()?;
        let mut reader = self.reader()?.clone();

        let ogj = si_key.object(&mut reader, None)?.ok_or(Error::Format(
            "streamer info key payload is null".to_string(),
        ))?;

        let mut objs: Box<ReaderList> = ogj
            .downcast::<ReaderList>()
            .map_err(|_| Error::Format("streamer info key payload is not a TList".to_string()))?;

        for i in (0..objs.len()).rev() {
            let obj = objs.remove(i);

            if obj.class() == "TStreamerInfo" {
                let obj: Box<StreamerInfo> = obj
                    .downcast::<StreamerInfo>()
                    .map_err(|_| Error::Format("failed to downcast TStreamerInfo".to_string()))?;
                self.sinfos.push(*obj);
            } else {
                let cls = obj.class().to_string();
                let mut list: Box<ReaderList> = obj.downcast::<ReaderList>().map_err(|_| {
                    Error::Format(format!("unexpected streamer info entry class `{cls}`"))
                })?;
                for j in (0..list.len()).rev() {
                    let _jobj = list.remove(j);
                    // let obj: Box<StreamerInfo> = jobj.downcast::<StreamerInfo>().unwrap();
                    // trace!("\tobj.name = {}", obj.name());
                }
            }
        }

        Ok(())
    }
}
