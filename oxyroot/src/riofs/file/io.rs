use std::fmt::{Debug, Display, Formatter};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::riofs::{Error, Result};

/// Thread-safe positional reader used by [`RootFileReader`] so clones can share
/// a single underlying source without per-clone file descriptors.
pub(crate) trait ReadAt: Send + Sync {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()>;
}

#[cfg(unix)]
impl ReadAt for File {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(self, buf, offset)
    }
}

#[cfg(windows)]
impl ReadAt for File {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let cur_offset = offset.checked_add(done as u64).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "read offset overflow")
            })?;
            let n = std::os::windows::fs::FileExt::seek_read(self, &mut buf[done..], cur_offset)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "failed to fill whole buffer",
                ));
            }
            done += n;
        }
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
struct MutexFile(Mutex<File>);

#[cfg(not(any(unix, windows)))]
impl ReadAt for MutexFile {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| std::io::Error::other("reader mutex poisoned"))?;
        guard.seek(SeekFrom::Start(offset))?;
        guard.read_exact(buf)
    }
}

struct MutexReadAt<R>(Mutex<R>);

impl<R: Read + Seek + Send> ReadAt for MutexReadAt<R> {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| std::io::Error::other("reader mutex poisoned"))?;
        guard.seek(SeekFrom::Start(offset))?;
        guard.read_exact(buf)
    }
}

struct BytesReadAt<B>(B);

impl<B: AsRef<[u8]> + Send + Sync> ReadAt for BytesReadAt<B> {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        let data = self.0.as_ref();
        let start = usize::try_from(offset).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "failed to fill whole buffer",
            )
        })?;
        let end = start.checked_add(buf.len()).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "failed to fill whole buffer",
            )
        })?;
        let slice = data.get(start..end).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "failed to fill whole buffer",
            )
        })?;
        buf.copy_from_slice(slice);
        Ok(())
    }
}

#[derive(Default, Clone)]
pub(crate) struct RootFileReader {
    pub(crate) path: Option<PathBuf>,
    pub(crate) reader: Option<Arc<dyn ReadAt>>,
}

impl Debug for RootFileReader {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootFileReader")
            .field("path", &self.path)
            .field("reader", &self.reader.as_ref().map(|_| ".."))
            .finish()
    }
}

impl Display for RootFileReader {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}", path.display()),
            None => f.write_str("<reader>"),
        }
    }
}

impl RootFileReader {
    pub(crate) fn new<P>(path: P) -> Result<Self>
    where
        P: AsRef<Path>,
    {
        let f = File::open(path.as_ref())?;
        #[cfg(any(unix, windows))]
        let reader: Arc<dyn ReadAt> = Arc::new(f);
        #[cfg(not(any(unix, windows)))]
        let reader: Arc<dyn ReadAt> = Arc::new(MutexFile(Mutex::new(f)));
        Ok(Self {
            path: Some(path.as_ref().to_path_buf()),
            reader: Some(reader),
        })
    }

    pub(crate) fn from_reader<R>(reader: R) -> Self
    where
        R: Read + Seek + Send + 'static,
    {
        Self {
            path: None,
            reader: Some(Arc::new(MutexReadAt(Mutex::new(reader)))),
        }
    }

    pub(crate) fn from_bytes<B>(bytes: B) -> Self
    where
        B: AsRef<[u8]> + Send + Sync + 'static,
    {
        Self {
            path: None,
            reader: Some(Arc::new(BytesReadAt(bytes))),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_read_at(reader: Arc<dyn ReadAt>) -> Self {
        Self {
            path: None,
            reader: Some(reader),
        }
    }

    pub(crate) fn read_at_into(&self, start: u64, len: usize, dst: &mut Vec<u8>) -> Result<()> {
        let reader = self
            .reader
            .as_ref()
            .ok_or(Error::InvalidFileMode("file is not opened".to_string()))?;
        if let Some(extra) = len.checked_sub(dst.len()) {
            dst.try_reserve(extra).map_err(|e| {
                Error::Format(format!("read_at allocation failed for {len} bytes: {e}"))
            })?;
        }
        dst.resize(len, 0);
        reader.read_exact_at(dst, start)?;
        Ok(())
    }

    pub(crate) fn read_at(&self, start: u64, len: u64) -> Result<Vec<u8>> {
        let len = usize::try_from(len)
            .map_err(|_| Error::Format(format!("read_at length overflow: {len}")))?;
        let mut buf = Vec::new();
        self.read_at_into(start, len, &mut buf)?;
        Ok(buf)
    }
}

#[derive(Default, Debug)]
pub(crate) struct RootFileWriter {
    pub(crate) writer: Option<BufWriter<File>>,
    cursor: Option<u64>,
}

impl RootFileWriter {
    pub(crate) fn new<P>(path: P) -> Result<Self>
    where
        P: AsRef<Path>,
    {
        let f = File::create(path.as_ref())?;
        let buf_writer = BufWriter::new(f);
        let reader = Self {
            writer: Some(buf_writer),
            cursor: Some(0),
        };
        Ok(reader)
    }

    pub(crate) fn write_at(&mut self, buf: &[u8], start: u64) -> Result<()> {
        let writer = self
            .writer
            .as_mut()
            .ok_or(Error::InvalidFileMode("file is not opened".to_string()))?;
        // Avoid calling `BufWriter::seek` on contiguous writes because stdlib
        // flushes the internal buffer on every `seek`, even when the position
        // matches the current offset.
        if self.cursor != Some(start) {
            self.cursor = None;
            writer.seek(SeekFrom::Start(start))?;
        }
        self.cursor = None;
        writer.write_all(buf)?;
        self.cursor = Some(start + buf.len() as u64);
        Ok(())
    }
}

// impl Clone for RootFileWriter {
//     fn clone(&self) -> Self {
//         RootFileWriter::new(&self.path).unwrap()
//     }
// }

#[derive(Default)]
pub(crate) enum RootFileInner {
    Reader(RootFileReader),
    Writer(RootFileWriter),
    #[default]
    None,
}
