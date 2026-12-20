use std::cell::RefCell;
use std::fmt::{Debug, Display, Formatter};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::riofs::{Error, Result};

pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

#[derive(Default, Clone)]
pub(crate) struct RootFileReader {
    pub(crate) path: Option<PathBuf>,
    pub(crate) reader: Option<Rc<RefCell<dyn ReadSeek>>>,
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
        let buf_reader = BufReader::new(f);
        let reader = Self {
            path: Some(path.as_ref().to_path_buf()),
            reader: Some(Rc::new(RefCell::new(buf_reader))),
        };
        Ok(reader)
    }

    pub(crate) fn from_reader<R>(reader: R) -> Self
    where
        R: Read + Seek + 'static,
    {
        Self {
            path: None,
            reader: Some(Rc::new(RefCell::new(reader))),
        }
    }

    pub(crate) fn read_at(&mut self, start: u64, len: u64) -> Result<Vec<u8>> {
        let mut reader = self
            .reader
            .as_ref()
            .ok_or(Error::FileIsNotOpened)?
            .borrow_mut();
        reader.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0; len as usize];
        reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}

#[derive(Default, Debug)]
pub(crate) struct RootFileWriter {
    pub(crate) writer: Option<BufWriter<File>>,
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
        };
        Ok(reader)
    }

    pub(crate) fn write_at(&mut self, buf: &[u8], start: u64) -> Result<()> {
        self.writer
            .as_mut()
            .ok_or(Error::FileIsNotOpened)?
            .seek(SeekFrom::Start(start))?;
        self.writer
            .as_mut()
            .ok_or(Error::FileIsNotOpened)?
            .write_all(buf)?;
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
