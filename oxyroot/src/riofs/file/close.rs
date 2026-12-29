use crate::riofs::file::io::{RootFileInner, RootFileReader, RootFileWriter};
use crate::riofs::file::root::RootFile;
use crate::riofs::{Error, Result};

impl RootFile {
    /// Flush directory keys, `TStreamerInfo` records, free segments, and the file header to disk.
    ///
    /// Idempotent on already-closed writers and a no-op on read-only files.
    /// Once closed, subsequent writes to this `RootFile` return an error.
    ///
    /// # `close` vs [`RootFile::finish`]
    ///
    /// Both methods perform the exact same finalization work:
    /// - Use `close(&mut self)` when you only have a `&mut RootFile` (e.g. from a
    ///   struct field or helper function) or want to call it explicitly before
    ///   dropping the handle.
    /// - Use [`finish(self)`](Self::finish) when you want to consume the handle
    ///   by value at the end of a scope so the compiler guarantees nothing else
    ///   can write to it afterward.
    ///
    /// ```rust
    /// use oxyroot::{Compression, RootFile};
    ///
    /// let path = std::env::temp_dir().join("oxyroot_doctest_close_vs_finish.root");
    /// let mut file = RootFile::create_with_compression(&path, Compression::None)?;
    /// file.close()?;
    /// // Or equivalently, consuming `file`:
    /// let file = RootFile::create_with_compression(&path, Compression::None)?;
    /// file.finish()?;
    /// # std::fs::remove_file(&path).ok();
    /// # Ok::<(), oxyroot::Error>(())
    /// ```
    pub fn close(&mut self) -> crate::Result<()> {
        if self.closed || !matches!(self.inner, RootFileInner::Writer(_)) {
            return Ok(());
        }
        let mut dir = std::mem::take(&mut self.dir);
        let res = dir.close(self);
        self.dir = dir;
        res?;
        self.write_streamer_info()?;
        self.write_free_segments()?;
        self.write_header()?;
        // Flush the `BufWriter` so small files reach disk even though the
        // buffered data is below the 8 KiB write-through threshold.
        self.flush()?;
        self.closed = true;
        self.inner = RootFileInner::None;

        Ok(())
    }

    /// Consume this `RootFile` and finalize it to disk, returning any I/O or
    /// serialization error.
    ///
    /// Performs the same work as [`RootFile::close`] but takes `self` by value,
    /// preventing accidental further writes after finalization. Prefer calling
    /// `finish()` or [`RootFile::close`] explicitly over relying on `Drop`,
    /// which ignores finalization errors.
    pub fn finish(mut self) -> crate::Result<()> {
        self.close()
    }

    pub(crate) fn reader(&self) -> Result<&RootFileReader> {
        match &self.inner {
            RootFileInner::Reader(r) => Ok(r),
            RootFileInner::Writer(_) => Err(Error::InvalidFileMode(
                "file is opened write-only".to_string(),
            )),
            _ => Err(Error::InvalidFileMode("file is not opened".to_string())),
        }
    }

    pub(crate) fn reader_mut_clone(&self) -> Result<RootFileReader> {
        Ok(self.reader()?.clone())
    }

    pub(crate) fn writer(&mut self) -> Result<&mut RootFileWriter> {
        match &mut self.inner {
            RootFileInner::Writer(w) => Ok(w),
            RootFileInner::Reader(_) => Err(Error::InvalidFileMode(
                "file is opened read-only".to_string(),
            )),
            _ => Err(Error::InvalidFileMode("file is not opened".to_string())),
        }
    }

    pub(crate) fn read_at(&self, start: u64, len: u64) -> Result<Vec<u8>> {
        let reader = self.reader()?.clone();
        reader.read_at(start, len)
    }

    pub(crate) fn write_at(&mut self, buf: &[u8], start: u64) -> Result<()> {
        let writer = self.writer()?;
        writer.write_at(buf, start)
    }

    /// Flush any buffered file data to disk. `RootFileWriter` wraps its
    /// handle in a `BufWriter` (8 KiB): for small files the data can stay
    /// buffered past `close` (the header, for instance), leaving a truncated
    /// or empty file on disk. Every close path must flush explicitly.
    pub(crate) fn flush(&mut self) -> Result<()> {
        use std::io::Write;
        match &mut self.inner {
            RootFileInner::Writer(w) => {
                let buf = w
                    .writer
                    .as_mut()
                    .ok_or_else(|| Error::InvalidFileMode("file is not opened".to_string()))?;
                buf.flush()?;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
