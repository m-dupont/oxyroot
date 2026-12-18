use crate::rcompress::Compression;
use crate::rdict::streamers::db::{DBSTREAMER, try_streamer_info};
use crate::riofs::consts;
use crate::rtree::tree::reader::ReaderTree;
use crate::utils::is_cxx_builtin;
use std::cell::RefCell;
use std::fmt::{Debug, Display, Formatter};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::ptr::addr_of;
use std::rc::Rc;

use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{Marshaler, StreamerInfoContext};
use crate::rcont::list::{ReaderList, WriterList};
use crate::rdict::streamers::db::streamer_info_from;
use crate::rdict::{Streamer, StreamerInfo, Visitor};
use crate::riofs::blocks::{FreeList, FreeSegments};
use crate::riofs::consts::kStartBigFile;
use crate::riofs::dir::TDirectoryFile;
use crate::riofs::key::{Key, KeyInfo};
use crate::riofs::{Error, Result};
use crate::rmeta::ESTLType;
use crate::root::traits::Named;
use crate::rtypes::FactoryItemRead;
use crate::rtypes::factory::FactoryItemWrite;
use crate::utils::is_core_type;
use crate::{Object, rvers};
use log::{debug, trace, warn};
use regex::Regex;
use std::sync::OnceLock;
use uuid::Uuid;

/// Pre-compiled regex for extracting the element type name from a
/// `vector<...>` template type name. Compiled once, reused across calls.
///
/// The element class allows spaces as well as letters, digits and `_`:
/// struct `Vec<T>` members write the canonical ROOT element spelling, which
/// for several primitives is a two-word type (`signed char`, `unsigned
/// char`, `unsigned short`, `unsigned int`, `unsigned long`).
fn vector_type_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"vector<([A-Za-z_0123456789 ]+)>").unwrap())
}

const HEADER_LEN: u64 = 64;
const HEADER_EXTRA_LEN: u64 = 12;
// 64: small file + extra space for big file
const ROOT_MAGIC: &str = "root";

#[derive(Default, Debug)]
struct RootFileHeader {
    version: i32,
    begin: i64,
    end: i64,
    seek_free: i64,
    n_bytes_free: i32,
    n_free: i32,
    n_bytes_name: i32,
    units: u8,
    compression: i32,
    seek_info: i64,
    n_bytes_info: i32,
    uuid: Uuid,
}

impl RootFileHeader {
    /// Return the ROOT `fCompress` setting configured on this file.
    pub fn compression(&self) -> i32 {
        self.compression
    }
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

#[derive(Default, Clone)]
pub(crate) struct RootFileReader {
    path: Option<PathBuf>,
    reader: Option<Rc<RefCell<dyn ReadSeek>>>,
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
    path: PathBuf,
    writer: Option<BufWriter<File>>,
}

impl RootFileWriter {
    pub(crate) fn new<P>(path: P) -> Result<Self>
    where
        P: AsRef<Path>,
    {
        let f = File::create(path.as_ref())?;
        let buf_writer = BufWriter::new(f);
        let reader = Self {
            path: path.as_ref().to_path_buf(),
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
enum RootFileInner {
    Reader(RootFileReader),
    Writer(RootFileWriter),
    #[default]
    None,
}

/// Rust equivalent of [`TFile`](https://root.cern/doc/master/classTFile.html).
///
/// Construct a reader with [`RootFile::open`], [`RootFile::from_reader`], or
/// [`RootFile::from_bytes`] (then read keys via [`RootFile::get_tree`],
/// [`RootFile::get_th1d`], or [`RootFile::get`]), or construct a writer with
/// [`RootFile::create`] or [`RootFile::create_with_compression`] (configure
/// compression with [`RootFile::set_compression`], write objects via
/// [`WriterTree::write`](crate::WriterTree::write) or [`RootFile::put`], and finalize
/// with [`RootFile::close`] or [`RootFile::finish`]). Dropping a writable `RootFile`
/// also performs best-effort finalization, though calling `close` or `finish` explicitly
/// is recommended to observe I/O errors.
#[derive(Default)]
pub struct RootFile {
    inner: RootFileInner,
    header: RootFileHeader,
    spans: FreeList,
    sinfos: RootFileStreamerInfoContext,
    dir: TDirectoryFile,
    id: String,
    closed: bool,
}

impl RootFile {
    pub(crate) fn n_bytes_name(&self) -> i32 {
        self.header.n_bytes_name
    }

    pub(crate) fn version(&self) -> i32 {
        self.header.version
    }

    pub(crate) fn begin(&self) -> i64 {
        self.header.begin
    }

    pub(crate) fn end(&self) -> i64 {
        self.header.end
    }

    fn open_with_reader(reader: RootFileReader) -> crate::Result<Self> {
        let inner = RootFileInner::Reader(reader);

        let mut f = RootFile {
            inner,
            header: RootFileHeader::default(),
            spans: FreeList::default(),
            sinfos: RootFileStreamerInfoContext::default(),
            dir: TDirectoryFile::default(),
            id: String::new(),
            closed: false,
        };

        f.read_header()?;

        Ok(f)
    }

    /// Open a local `.root` file for reading (buffered internally with [`BufReader`]).
    ///
    /// To read from an in-memory buffer or a custom [`Read`] + [`Seek`] source, use
    /// [`RootFile::from_bytes`] or [`RootFile::from_reader`].
    pub fn open<P>(path: P) -> crate::Result<Self>
    where
        P: AsRef<Path>,
    {
        Self::open_with_reader(RootFileReader::new(path)?)
    }

    /// Open a `.root` stream from any [`Read`] + [`Seek`] source for reading.
    ///
    /// Unlike [`RootFile::open`], this constructor does **not** wrap `reader` in a
    /// [`BufReader`], so callers keep full control over buffering (e.g. avoiding extra
    /// copies on [`Cursor`](std::io::Cursor) or unwanted read-ahead on HTTP/XRootD
    /// range readers; wrap slow unbuffered sources in [`BufReader::new`] yourself if
    /// needed).
    ///
    /// # Example
    ///
    /// ```rust
    /// use std::io::Cursor;
    /// use oxyroot::RootFile;
    ///
    /// let bytes = std::fs::read("examples/from_uproot/data/simple.root")?;
    /// let mut file = RootFile::from_reader(Cursor::new(bytes))?;
    /// let tree = file.get_tree("tree")?;
    /// assert_eq!(tree.entries(), 4);
    /// # Ok::<(), oxyroot::Error>(())
    /// ```
    pub fn from_reader<R>(reader: R) -> crate::Result<Self>
    where
        R: Read + Seek + 'static,
    {
        Self::open_with_reader(RootFileReader::from_reader(reader))
    }

    /// Open a `.root` file directly from an in-memory byte container (`Vec<u8>`,
    /// `&'static [u8]` such as `include_bytes!`, `Arc<[u8]>`, `Box<[u8]>`, etc.).
    ///
    /// # Example
    ///
    /// ```rust
    /// use oxyroot::RootFile;
    ///
    /// let bytes = std::fs::read("examples/from_uproot/data/simple.root")?;
    /// let mut file = RootFile::from_bytes(bytes)?;
    /// let vals: Vec<i32> = file.get_tree("tree")?.branch("one").unwrap().as_iter()?.collect();
    /// assert_eq!(vals, vec![1, 2, 3, 4]);
    /// # Ok::<(), oxyroot::Error>(())
    /// ```
    pub fn from_bytes<B>(bytes: B) -> crate::Result<Self>
    where
        B: AsRef<[u8]> + 'static,
    {
        Self::from_reader(std::io::Cursor::new(bytes))
    }

    /// Create a new writable ROOT file at `path` (defaulting to [`Compression::Zlib(1)`](Compression::Zlib)).
    pub fn create<P>(path: P) -> crate::Result<Self>
    where
        P: AsRef<Path>,
    {
        Self::create_with_compression(path, Compression::default())
    }

    /// Create a new writable ROOT file at `path` with the given [`Compression`] setting.
    ///
    /// Validates `compression` before creating the file on disk so an invalid
    /// compression level leaves no partial file behind.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::Compression`] wrapping
    /// [`CompressionError::InvalidCompressionLevel`](crate::CompressionError::InvalidCompressionLevel)
    /// if the compression level is not in `1..=9`, or [`crate::Error::Io`] if
    /// the file cannot be created.
    pub fn create_with_compression<P>(path: P, compression: Compression) -> crate::Result<Self>
    where
        P: AsRef<Path>,
    {
        let raw_compression = compression.to_root_code()?;

        let s = path.as_ref().to_string_lossy().into_owned();
        let writer = RootFileWriter::new(path)?;

        let inner = RootFileInner::Writer(writer);

        let header = RootFileHeader {
            version: rvers::ROOT,
            begin: consts::kBEGIN,
            end: consts::kBEGIN,
            units: 4,
            compression: raw_compression,
            ..Default::default()
        };

        let mut spans = FreeList::default();
        spans.append(FreeSegments::new(header.begin, consts::kStartBigFile));

        let dir = TDirectoryFile::new(s.clone());

        let mut f = RootFile {
            inner,
            header,
            spans,
            sinfos: RootFileStreamerInfoContext::default(),
            dir,
            id: s.clone(),
            closed: false,
        };

        let name_len = f.dir.dir().named().size_of();
        trace!(";RootFile.create.f.dir.dir.named.Sizeof:{}", name_len);
        trace!(
            ";RootFile.create.f.dir.dir.named.name:{}",
            f.dir.dir().named().name
        );
        trace!(
            ";RootFile.create.f.dir.dir.named.title:{}",
            f.dir.dir().named().title
        );
        trace!(";RootFile.create.f.version:{}", f.version());
        trace!(
            ";RootFile.create.f.dir.recordSize:{}",
            TDirectoryFile::record_size(f.version())
        );

        let obj_len = name_len + TDirectoryFile::record_size(f.version()) as i32;
        trace!(";RootFile.create.f.objlen:{}", obj_len);

        let mut key = Key::new(
            f.dir.dir().named().name.clone(),
            f.dir.dir().named().title.clone(),
            "TFile".to_string(),
            obj_len,
            &mut f,
        )?;

        // The TFile header key must stay uncompressed regardless of the
        // compression setting: it is read first and ROOT writes it raw.
        let saved_compression = f.header.compression;
        f.header.compression = 0;

        f.header.n_bytes_name = key.key_len() + name_len;
        trace!(
            ";RootFile.create.f.header.n_bytes_name:{}",
            f.header.n_bytes_name
        );
        f.dir.n_bytes_name = key.key_len() + name_len;

        f.dir.seek_dir = key.seek_key();
        trace!(";RootFile.create.f.dir.seek_dir:{}", f.dir.seek_dir);

        f.write_header()?;

        let mut buf = WBuffer::new(0);
        buf.write_string(&f.id)?;
        buf.write_string(f.title())?;

        f.dir_info().marshal(&mut buf)?;

        let buf = buf.buffer();
        trace!(";RootFile.create.buf_for_key.len:{:?}", buf.len());

        key.set_buffer(buf, false);

        key.write_to_file(f.writer()?)?;

        f.header.compression = saved_compression;

        Ok(f)
    }

    /// Set the [`Compression`] algorithm and level used when writing this file.
    ///
    /// On error, the existing compression setting is left unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::Compression`] wrapping
    /// [`CompressionError::InvalidCompressionLevel`](crate::CompressionError::InvalidCompressionLevel)
    /// if the compression level is not in `1..=9`.
    pub fn set_compression(&mut self, compression: Compression) -> crate::Result<()> {
        self.header.compression = compression.to_root_code()?;
        Ok(())
    }

    pub(crate) fn put_object<T>(&mut self, name: &str, obj: &T) -> Result<()>
    where
        T: FactoryItemWrite,
    {
        if name.is_empty() {
            return self.put_object_in_dir(&[], "", obj);
        }
        let (dir_segments, leaf_name) = split_object_path(name)?;
        self.put_object_in_dir(&dir_segments, leaf_name, obj)
    }

    pub(crate) fn put_object_in_dir<T>(
        &mut self,
        dir_path: &[String],
        name: &str,
        obj: &T,
    ) -> Result<()>
    where
        T: FactoryItemWrite,
    {
        trace!(";TDirectoryFile.put.name:{:?}", name);
        let seek_pdir = self.ensure_dir_path(dir_path)?;

        let name = if name.is_empty() { obj.name() } else { name };
        let title = obj.title();

        trace!(";TDirectoryFile.put.name:{:?}", name);
        trace!(";TDirectoryFile.put.title:{:?}", title);

        let mut cycle = 0;

        {
            let target_dir = self.dir_at(dir_path)?;
            for key in target_dir.keys().iter() {
                if key.name() != name {
                    continue;
                }
                if key.class_name() != obj.class() {
                    return Err(Error::KeyClassMismatch {
                        key: key.name().to_string(),
                        key_class: key.class_name().to_string(),
                        obj_class: obj.class().to_string(),
                    });
                }

                if key.cycle() > cycle {
                    cycle = key.cycle();
                }
            }
        }

        cycle += 1;
        let typename = obj.class();
        trace!(";TDirectoryFile.put.typename:{:?}", typename);
        trace!(
            ";TDirectoryFile.put.is_core_type:{:?}",
            is_core_type(typename)
        );

        if !is_core_type(typename) {
            let _cxx = typename;
            let streamer = streamer_info_from(obj, &mut self.dir)?;
            self.add_streamer_info(streamer);
        }

        let mut key = Key::new_from_object_in_dir(name, title, obj.class(), obj, self, seek_pdir)?;
        key.set_cycle(cycle as i16);
        key.write_to_file(self.writer()?)?;
        self.dir_at_mut(dir_path)?.keys.push(key);
        Ok(())
    }

    pub(crate) fn add_streamer_info(&mut self, si: StreamerInfo) {
        if self.sinfos.list().iter().any(|s| s.name() == si.name()) {
            return;
        }

        self.sinfos.push(si);
        trace!(
            ";TDirectoryFile.put.file.sinfos.len:{:?}",
            self.sinfos.list.len()
        );
    }

    /// Flush directory keys, `TStreamerInfo` records, free segments, and the file header to disk.
    ///
    /// Idempotent on already-closed writers and a no-op on read-only files.
    /// Once closed, subsequent writes to this `RootFile` return an error.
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
    /// Prefer calling `finish()` (or [`RootFile::close`]) explicitly over
    /// relying on `Drop`, which ignores finalization errors.
    pub fn finish(mut self) -> crate::Result<()> {
        self.close()
    }

    fn reader(&self) -> Result<&RootFileReader> {
        match &self.inner {
            RootFileInner::Reader(r) => Ok(r),
            RootFileInner::Writer(_) => Err(Error::FileIsOpenedWriteOnly),
            _ => Err(Error::FileIsNotOpened),
        }
    }

    pub(crate) fn reader_mut_clone(&self) -> Result<RootFileReader> {
        Ok(self.reader()?.clone())
    }

    pub(crate) fn writer(&mut self) -> Result<&mut RootFileWriter> {
        match &mut self.inner {
            RootFileInner::Writer(w) => Ok(w),
            RootFileInner::Reader(_) => Err(Error::FileIsOpenedReadOnly),
            _ => Err(Error::FileIsNotOpened),
        }
    }

    pub(crate) fn read_at(&self, start: u64, len: u64) -> Result<Vec<u8>> {
        let mut reader = self.reader()?.clone();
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
                let buf = w.writer.as_mut().ok_or(Error::FileIsNotOpened)?;
                buf.flush()?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn read_header(&mut self) -> Result<()> {
        trace!("start to read header");
        let buf = self.read_at(0, HEADER_LEN + HEADER_EXTRA_LEN)?;
        let mut r = RBuffer::new(&buf, 0);
        // let mut magic: [u8; 4] = [0; 4];
        let magic = r.read_array_u8(4)?;

        trace!("magic = {:?}", magic);

        assert_eq!(magic, ROOT_MAGIC.as_bytes());

        let version = r.read_i32()?;
        trace!("version = {}", version);

        self.header.begin = r.read_i32()? as i64;
        let is_64 = version > 1000000;

        self.header.end = if is_64 {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };

        self.header.seek_free = if is_64 {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };

        self.header.n_bytes_free = r.read_i32()?;
        self.header.n_free = r.read_i32()?;
        self.header.n_bytes_name = r.read_i32()?;
        self.header.units = r.read_u8()?;
        self.header.compression = r.read_i32()?;

        self.header.seek_info = if is_64 {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };

        self.header.n_bytes_info = r.read_i32()?;

        self.header.version = version % 1000000;
        trace!("version = {}", version);

        let _ = r.read_u16()?;
        // let mut uuid: [u8; 16] = [0; 16];
        let uuid = r.read_array_u8(16)?;
        let uuid = <&[u8; 16]>::try_from(uuid)?;
        self.header.uuid = Uuid::from_bytes(*uuid);

        trace!("uuid = {}", self.header.uuid);

        let mut dir = TDirectoryFile::read_dir_info(self)?;

        if self.header.seek_free > 0 {
            self.read_free_segments()?;
        }

        if self.header.seek_info > 0 {
            self.read_streamer_info()?;
        }

        dir.read_keys(self)?;

        self.dir = dir;

        // f.version %= 1000000

        Ok(())
    }

    pub(crate) fn set_end(&mut self, pos: i64) -> Result<()> {
        trace!(";RootFile.set_end.pos:{:?}", pos);
        self.header.end = pos;
        let blk = self
            .spans
            .vec()
            .last_mut()
            .ok_or(Error::Format("empty free-segment span list".to_string()))?;
        if blk.last != kStartBigFile {
            return Err(Error::Format(format!(
                "set_end: last free segment must end at kStartBigFile ({}), got {}",
                kStartBigFile, blk.last
            )));
        }
        blk.first = pos;
        Ok(())
    }

    fn write_header(&mut self) -> Result<()> {
        self.header.n_free = self.spans.len() as i32;

        let mut w = WBuffer::new(self.begin() as u32);

        let mut version = self.version();
        if self.is_big_file()
            || self.header.seek_free > kStartBigFile
            || self.header.seek_info > kStartBigFile
        {
            if version < 1000000 {
                version += 1000000;
            }
            self.header.units = 8
        }

        w.write_array_u8(ROOT_MAGIC.as_bytes())?;
        w.write_i32(version)?;
        w.write_i32(self.header.begin as i32)?;

        if version < 1000000 {
            w.write_i32(self.header.end as i32)?;
            w.write_i32(self.header.seek_free as i32)?;
            w.write_i32(self.header.n_bytes_free)?;
            w.write_i32(self.header.n_free)?;
            w.write_i32(self.header.n_bytes_name)?;
            w.write_u8(self.header.units)?;
            w.write_i32(self.header.compression)?;
            w.write_i32(self.header.seek_info as i32)?;
            w.write_i32(self.header.n_bytes_info)?;
        } else {
            w.write_i64(self.header.end)?;
            w.write_i64(self.header.seek_free)?;
            w.write_i32(self.header.n_bytes_free)?;
            w.write_i32(self.header.n_free)?;
            w.write_i32(self.header.n_bytes_name)?;
            w.write_u8(self.header.units)?;
            w.write_i32(self.header.compression)?;
            w.write_i64(self.header.seek_info)?;
            w.write_i32(self.header.n_bytes_info)?;
        }

        // TODO: marshal uuid version
        w.write_i16(rvers::UUID)?;
        w.write_array_u8(self.header.uuid.as_ref())?;

        let buf = vec![0; self.header.begin as usize];
        self.write_at(&buf, 0)?;

        let buf = w.buffer();
        trace!(";RootFile.write_header.buf.len:{:?}", buf.len());
        self.write_at(&buf, 0)?;

        //

        Ok(())
    }

    fn read_free_segments(&mut self) -> Result<()> {
        trace!("read_free_segments");
        let buf = self.read_at(
            self.header.seek_free as u64,
            self.header.n_bytes_free as u64,
        )?;
        if buf.len() != self.header.n_bytes_free as usize {
            return Err(Error::CantReadAmountOfBytesFromFile {
                requested: self.header.n_bytes_free as usize,
                read: buf.len(),
            });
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

    fn read_streamer_info(&mut self) -> Result<()> {
        if self.header.seek_info <= 0 || self.header.seek_info >= self.end() {
            return Err(Error::InvalidPointerToStreamerInfo {
                seek: self.header.seek_info,
                min_allowed: 0,
                max_allowed: self.end(),
            });
        }

        let buf = self.read_at(
            self.header.seek_info as u64,
            self.header.n_bytes_info as u64,
        )?;

        if buf.len() != self.header.n_bytes_info as usize {
            return Err(Error::CantReadAmountOfBytesFromFile {
                requested: self.header.n_bytes_info as usize,
                read: buf.len(),
            });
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

    fn write_streamer_info(&mut self) -> Result<()> {
        trace!(
            ";RootFile.write_streamer_info.f.sinfos.init.len:{}",
            self.sinfos.list().len()
        );

        self.find_deep_streamer()?;

        trace!(
            ";RootFile.write_streamer_info.f.sinfos.after_find_deep_streamer.len:{}",
            self.sinfos.list().len()
        );

        let mut sinfos = WriterList::new();
        let binding = self.sinfos.list.clone();
        for si in binding.as_ref() {
            trace!(";RootFile.write_streamer_info.for_loop.add:{:?}", si.name());
            sinfos.push(si, RefKey::Ptr(addr_of!(*si) as usize));
        }

        if self.header.seek_info != 0 {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "overwriting an existing StreamerInfo record (seek_info != 0) is not supported",
            )));
        }

        trace!(
            ";RootFile.write_streamer_info.sinfos.title:{}",
            sinfos.title()
        );
        trace!(
            ";RootFile.write_streamer_info.sinfos.class:{}",
            sinfos.class()
        );

        let key = Key::new(
            "StreamerInfo".to_string(),
            sinfos.title().to_string(),
            sinfos.class().to_string(),
            0,
            self,
        )?;
        let offset = key.key_len();
        trace!(";RootFile.write_streamer_info.offset:{}", offset);

        let mut buf = WBuffer::new(offset as u32);

        sinfos.marshal(&mut buf)?;

        trace!(
            ";RootFile.write_streamer_info.buf.after_sinfos.len:{:?}",
            buf.p().len()
        );

        let key = Key::new_from_buffer(
            "StreamerInfo".to_string(),
            sinfos.title().to_string(),
            sinfos.class().to_string(),
            1,
            buf.buffer(),
            self,
        )?;

        self.header.seek_info = key.seek_key();
        self.header.n_bytes_info = key.n_bytes();

        trace!(
            ";RootFile.write_streamer_info.f.seek_info:{}",
            self.header.seek_info
        );
        trace!(
            ";RootFile.write_streamer_info.f.n_bytes_info:{}",
            self.header.n_bytes_info
        );

        key.write_to_file(self.writer()?)?;

        Ok(())
    }

    fn write_free_segments(&mut self) -> Result<()> {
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

        if buf.pos() != nbytes.into() {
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

    fn find_deep_streamer(&mut self) -> Result<()> {
        trace!(";Rootfile.find_deep_streamer.call:true");
        trace!(
            ";Rootfile.find_deep_streamer.f.sinfos.len:{}",
            self.sinfos.list().len()
        );

        // let mut visited = Vec::new();
        let mut v = Vec::new();
        // Streamers found through `TStreamerObjectAny` elements that must be
        // added after the visitor loop (the closure borrows `self.sinfos`).
        let mut pending: Vec<StreamerInfo> = Vec::new();
        // Error captured inside the visitor closure (which cannot return
        // `Result`), checked after each `visitor.run` call.
        let mut visit_err: Option<Error> = None;

        #[derive(Debug)]
        struct DepsType {
            name: String,
            vers: i16,
        }

        for (i, si) in self.sinfos.list().iter().enumerate() {
            trace!(
                ";Rootfile.find_deep_streamer.for_loop.{i}.si.name:{:?}",
                si.name()
            );

            let mut visitor = Visitor::new(|_depth, se| {
                trace!(";Rootfile.find_deep_streamer.fnmut.se.name:{}", se.name());
                let name = se.name().to_string();
                match se {
                    Streamer::String(o) => {
                        let d = DepsType {
                            name: o.element.ename.to_string(),
                            vers: -1,
                        };
                        v.push(d)
                    }
                    Streamer::STLstring(o) => {
                        let d = DepsType {
                            name: o.streamer_stl.element.ename.to_string(),
                            vers: -1,
                        };
                        v.push(d)
                    }
                    Streamer::BasicType(_) => {}
                    Streamer::BasicPointer(_) => {}
                    Streamer::Stl(stl) => {
                        match &stl.vtype {
                            ESTLType::STLvector => {
                                let etn = se.item_type_name();
                                let Some(cap) = vector_type_regex().captures(etn) else {
                                    visit_err = Some(Error::Format(format!(
                                        "malformed vector type name `{etn}` in deep streamer lookup"
                                    )));
                                    return;
                                };
                                let etn = &cap[1];

                                // trace!(";StreamerInfo.visit.se.etn:{} {}", etn, depth);
                                trace!(";Rootfile.find_deep_streamer.fnmut.etn:{}", etn);

                                let d = DepsType {
                                    name: etn.to_string(),
                                    vers: -1,
                                };
                                v.push(d)

                                // itt.push(Box::new(empty::<StreamerInfo>()));
                                // todo!("Streamer::Stl");
                            }
                            _ => {
                                visit_err = Some(Error::Format(format!(
                                    "unsupported STL container type {:?} in deep streamer lookup",
                                    stl.vtype
                                )));
                            }
                        }
                    }
                    Streamer::Base(o) => {
                        let d = DepsType {
                            name,
                            vers: o.vbase() as i16,
                        };

                        v.push(d);
                    }
                    Streamer::Object(o) => {
                        let d = DepsType {
                            name: o.element.ename.to_string(),
                            vers: -1,
                        };
                        v.push(d)
                    }
                    Streamer::ObjectAny(o) => {
                        // A `TStreamerObjectAny` references a nested class that
                        // may be user-defined (and absent from the generated
                        // streamer database). The class streamer is already
                        // registered explicitly by the tree writer
                        // (`WBranch::new` registers every record of a nested
                        // struct through
                        // `make_all_streamer_infos_for_marshaler_type`), and
                        // `add_streamer_info` deduplicates by name, so the
                        // deep-streamer lookup only applies as a fallback when
                        // the class is not yet known — and must not panic
                        // when it cannot be found.
                        let ename = o.element.ename.to_string();
                        if !is_core_type(&ename)
                            && !is_cxx_builtin(&ename)
                            && !self.sinfos.list().iter().any(|si| si.name() == ename)
                            && let Some(si) = DBSTREAMER.get(&ename, -1)
                        {
                            // Collect first: `add_streamer_info` takes
                            // `&mut self` while the visitor closure
                            // borrows `self.sinfos`.
                            pending.push(si);
                        }
                    }
                    Streamer::ObjectAnyPointer(o) => {
                        let ename = o.element.ename.trim_end_matches('*').to_string();
                        if !is_core_type(&ename)
                            && !is_cxx_builtin(&ename)
                            && !self.sinfos.list().iter().any(|si| si.name() == ename)
                            && let Some(si) = DBSTREAMER.get(&ename, -1)
                        {
                            pending.push(si);
                        }
                    }
                    Streamer::ObjectPointer(o) => {
                        let tname = o.element.ename.trim_end_matches('*').to_string();
                        let d = DepsType {
                            name: tname,
                            vers: -1,
                        };
                        v.push(d)
                    }
                }
            });
            visitor.run(0, si)?;
            if let Some(err) = visit_err {
                return Err(err);
            }
        }

        trace!(";Rootfile.find_deep_streamer.v.len:{}", v.len());

        // Snapshot of the already-registered streamer names: the tree writer
        // registers every record of a nested struct explicitly, through
        // `make_all_streamer_infos_for_marshaler_type` (Lot 6a/6b:
        // user-defined nested classes referenced through
        // `TStreamerObjectAny` / `TStreamerSTL` elements). A deep reference
        // to an already-known name must NOT re-resolve it, and a name absent
        // from the database must not panic either. The snapshot avoids
        // borrowing `self` across the `add_streamer_info` calls below.
        let known: Vec<String> = self
            .sinfos
            .list()
            .iter()
            .map(|si| si.name().to_string())
            .collect();

        for d in v.iter() {
            trace!(
                ";Rootfile.find_deep_streamer.v.{}.name:{:?} {}",
                d.name, d.name, d.vers
            );
            trace!(
                ";Rootfile.find_deep_streamer.v.{}.is_core_type:{:?}",
                d.name,
                is_core_type(&d.name),
            );
            trace!(
                ";Rootfile.find_deep_streamer.v.{}.is_cxx_builtin:{:?}",
                d.name,
                is_cxx_builtin(&d.name),
            );

            if is_core_type(&d.name) || is_cxx_builtin(&d.name) {
                continue;
            }
            // Skip names already registered in the file (dedup), then the
            // generated database, and degrade gracefully with a warning when
            // neither knows the class: the record is then read back through
            // the on-file streamer info alone.
            if known.contains(&d.name) {
                continue;
            }
            match try_streamer_info(&d.name, d.vers) {
                Ok(si) => self.add_streamer_info(si),
                Err(_) => {
                    warn!(
                        ";Rootfile.find_deep_streamer: class '{}' not found in the \
                         streamer database, skipping",
                        d.name
                    );
                }
            }
        }

        // Add the streamer infos collected through `TStreamerObjectAny`
        // elements (user-defined nested classes absent from the generated
        // streamer database). Done after the visitor loop because
        // `add_streamer_info` takes `&mut self` while the visitor closure
        // borrows `self.sinfos`.
        for si in pending {
            self.add_streamer_info(si);
        }

        // self.sinfos.extend(v);
        //
        // self.sinfos.list().iter().for_each(|si| {
        //     trace!(";Rootfile.find_deep_streamer.f.sinfos.name:{:?}", si.name());
        // });

        trace!(
            ";Rootfile.find_deep_streamer.f.sinfos.len:{}",
            self.sinfos.list().len()
        );

        Ok(())
    }

    fn dir_at(&self, segments: &[String]) -> Result<&TDirectoryFile> {
        let mut current = &self.dir;
        for seg in segments {
            current = current
                .subdirs
                .iter()
                .find(|d| d.dir().named().name() == seg)
                .ok_or_else(|| Error::KeyNotInFile {
                    key: seg.clone(),
                    file: self.id.clone(),
                })?;
        }
        Ok(current)
    }

    fn dir_at_mut(&mut self, segments: &[String]) -> Result<&mut TDirectoryFile> {
        let file_id = self.id.clone();
        let mut current = &mut self.dir;
        for seg in segments {
            current = current
                .subdirs
                .iter_mut()
                .find(|d| d.dir().named().name() == seg)
                .ok_or_else(|| Error::KeyNotInFile {
                    key: seg.clone(),
                    file: file_id.clone(),
                })?;
        }
        Ok(current)
    }

    fn resolve_dir_path(&mut self, segments: &[String]) -> Result<()> {
        if segments.is_empty() {
            return Ok(());
        }
        match &self.inner {
            RootFileInner::Reader(reader) => {
                let mut reader = reader.clone();
                let mut current = &mut self.dir;
                for seg in segments {
                    current = current.ensure_subdir_loaded(seg, &mut reader)?;
                }
                Ok(())
            }
            RootFileInner::Writer(_) => {
                let file_id = self.id.clone();
                let mut current = &self.dir;
                for seg in segments {
                    if let Some(next) = current
                        .subdirs
                        .iter()
                        .find(|d| d.dir().named().name() == seg)
                    {
                        current = next;
                    } else if let Some(k) = current.keys.iter().find(|k| k.name() == seg) {
                        return Err(Error::KeyClassMismatch {
                            key: seg.clone(),
                            key_class: k.class_name().to_string(),
                            obj_class: "TDirectoryFile".to_string(),
                        });
                    } else {
                        return Err(Error::KeyNotInFile {
                            key: seg.clone(),
                            file: file_id,
                        });
                    }
                }
                Ok(())
            }
            RootFileInner::None => Err(Error::FileIsNotOpened),
        }
    }

    pub(crate) fn ensure_dir_path(&mut self, segments: &[String]) -> Result<i64> {
        self.writer()?;
        let mut current_seek = self.dir.seek_dir;

        for i in 0..segments.len() {
            let seg = &segments[i];
            let parent_path = &segments[..i];
            let existing = {
                let parent = self.dir_at(parent_path)?;
                if let Some(sub) = parent
                    .subdirs
                    .iter()
                    .find(|d| d.dir().named().name() == seg)
                {
                    Some(sub.seek_dir)
                } else if let Some(k) = parent.keys.iter().find(|k| k.name() == seg) {
                    return Err(Error::KeyClassMismatch {
                        key: seg.clone(),
                        key_class: k.class_name().to_string(),
                        obj_class: "TDirectoryFile".to_string(),
                    });
                } else {
                    None
                }
            };

            if let Some(seek) = existing {
                current_seek = seek;
                continue;
            }

            let obj_len = TDirectoryFile::record_size(self.version()) as i32;
            let mut key = Key::new_in_dir(
                seg.clone(),
                seg.clone(),
                "TDirectoryFile".to_string(),
                obj_len,
                self,
                current_seek,
            )?;

            let mut subdir = TDirectoryFile::new(seg.clone());
            subdir.set_title(seg.clone());
            subdir.n_bytes_name = key.key_len();
            subdir.seek_dir = key.seek_key();
            subdir.seek_parent = current_seek;

            let mut buf = WBuffer::new(0);
            subdir.marshal(&mut buf)?;
            key.set_buffer(buf.buffer(), false);
            key.write_to_file(self.writer()?)?;

            current_seek = subdir.seek_dir;
            let parent = self.dir_at_mut(parent_path)?;
            parent.keys.push(key);
            parent.subdirs.push(subdir);
        }

        Ok(current_seek)
    }

    fn get_object(&mut self, name: &str) -> Result<Box<dyn FactoryItemRead>> {
        let (dir_segments, leaf_name) = split_object_path(name)?;
        self.get_object_in_dir(&dir_segments, leaf_name)
    }

    fn get_object_in_dir(
        &mut self,
        dir_segments: &[String],
        leaf_name: &str,
    ) -> Result<Box<dyn FactoryItemRead>> {
        self.resolve_dir_path(dir_segments)?;
        let mut reader = self.reader()?.clone();
        let target_dir = self.dir_at(dir_segments)?;
        target_dir.get_object(leaf_name, &mut reader, Some(&self.sinfos))
    }

    /// Open an existing subdirectory at `path` (e.g. `"mc/jets"`).
    ///
    /// Returns an error if any segment does not exist or is not a `TDirectoryFile`.
    pub fn dir(&mut self, path: &str) -> crate::Result<Directory<'_>> {
        let segments = split_dir_path(path)?;
        self.resolve_dir_path(&segments)?;
        Ok(Directory {
            file: self,
            path: segments,
        })
    }

    /// Create (or open, like `mkdir -p`) a subdirectory at `path` (e.g. `"mc/jets"`).
    ///
    /// Creates any missing parent directories and succeeds if the directory
    /// already exists. Returns an error if the file is read-only or if any path
    /// segment collides with an existing non-directory key.
    pub fn mkdir(&mut self, path: &str) -> crate::Result<Directory<'_>> {
        let segments = split_dir_path(path)?;
        self.ensure_dir_path(&segments)?;
        Ok(Directory {
            file: self,
            path: segments,
        })
    }

    /// Read an object of type `T` stored at `name` (root key or path such as `"a/b/obj"`).
    pub fn get<T: ReadableObject>(&mut self, name: &str) -> crate::Result<T> {
        T::read_from_file(self, name)
    }

    /// Write an object of type `T` at `name` (root key or path such as `"a/b/obj"`).
    ///
    /// Any missing parent subdirectories in the path are created automatically.
    pub fn put<T: WritableObject>(&mut self, name: &str, obj: &T) -> crate::Result<()> {
        obj.write_to_file(self, name)
    }

    /// Read a [`TTree`](ReaderTree) stored at `name` (root key or path such as `"a/b/tree"`).
    pub fn get_tree(&mut self, name: &str) -> crate::Result<ReaderTree> {
        self.get::<ReaderTree>(name)
    }

    /// Read a [`TH1D`](crate::TH1D) histogram stored at `name` (root key or path such as `"a/b/h1"`).
    pub fn get_th1d(&mut self, name: &str) -> crate::Result<crate::TH1D> {
        self.get::<crate::TH1D>(name)
    }

    /// Iterate over the key names stored at the root of this file.
    pub fn keys_name(&self) -> impl Iterator<Item = &str> {
        self.dir.keys().iter().map(|e| e.name())
    }

    /// Return metadata ([`KeyInfo`]) for all keys at the root of this file.
    pub fn keys(&self) -> Vec<KeyInfo> {
        self.dir.keys().iter().map(KeyInfo::from).collect()
    }
    pub(crate) fn dir_info(&self) -> &TDirectoryFile {
        &self.dir
    }
    pub(crate) fn mut_dir(&mut self) -> &mut TDirectoryFile {
        &mut self.dir
    }

    pub(crate) fn is_big_file(&self) -> bool {
        self.end() > consts::kStartBigFile
    }

    fn title(&self) -> &str {
        self.dir_info().dir().named().title()
    }
    /// Return the decoded [`Compression`] setting configured on this file, or
    /// `None` if the file header stores a legacy/unknown `fCompress` code.
    pub fn compression(&self) -> Option<Compression> {
        Compression::from_root_code(self.header.compression).ok()
    }

    /// Return the raw ROOT `fCompress` integer code configured on this file.
    pub fn raw_compression(&self) -> i32 {
        self.header.compression()
    }
}

impl Drop for RootFile {
    fn drop(&mut self) {
        if !self.closed && matches!(self.inner, RootFileInner::Writer(_)) {
            let _ = self.close();
        }
    }
}

/// Handle to a ROOT subdirectory (`TDirectoryFile`) inside a [`RootFile`].
///
/// Obtained via [`RootFile::dir`] (existing subdirectory), [`RootFile::mkdir`]
/// (create if missing), [`Directory::dir`], or [`Directory::mkdir`].
pub struct Directory<'a> {
    file: &'a mut RootFile,
    path: Vec<String>,
}

impl Directory<'_> {
    /// Return the name of this directory (the final path segment).
    pub fn name(&self) -> &str {
        self.path.last().map(String::as_str).unwrap_or("")
    }

    /// Return the slash-separated path of this directory from the file root.
    pub fn path(&self) -> String {
        self.path.join("/")
    }

    /// Return metadata ([`KeyInfo`]) for all keys stored directly in this directory.
    pub fn keys(&self) -> Vec<KeyInfo> {
        self.file
            .dir_at(&self.path)
            .map(|d| d.keys().iter().map(KeyInfo::from).collect())
            .unwrap_or_default()
    }

    /// Return the key names stored directly in this directory.
    pub fn keys_name(&self) -> Vec<&str> {
        self.file
            .dir_at(&self.path)
            .map(|d| d.keys().iter().map(|k| k.name()).collect())
            .unwrap_or_default()
    }

    /// Open an existing subdirectory relative to this directory.
    pub fn dir(&mut self, path: &str) -> crate::Result<Directory<'_>> {
        let mut full = self.path.clone();
        full.extend(split_dir_path(path)?);
        self.file.resolve_dir_path(&full)?;
        Ok(Directory {
            file: self.file,
            path: full,
        })
    }

    /// Create (or open, like `mkdir -p`) a subdirectory relative to this directory.
    pub fn mkdir(&mut self, path: &str) -> crate::Result<Directory<'_>> {
        let mut full = self.path.clone();
        full.extend(split_dir_path(path)?);
        self.file.ensure_dir_path(&full)?;
        Ok(Directory {
            file: self.file,
            path: full,
        })
    }

    /// Read an object of type `T` from `name` relative to this directory.
    pub fn get<T: ReadableObject>(&mut self, name: &str) -> crate::Result<T> {
        let mut full = self.path.clone();
        let (sub_dirs, leaf) = split_object_path(name)?;
        full.extend(sub_dirs);
        T::read_from_file_in_dir(self.file, &full, leaf)
    }

    /// Read a [`TTree`](ReaderTree) from `name` relative to this directory.
    pub fn get_tree(&mut self, name: &str) -> crate::Result<ReaderTree> {
        self.get::<ReaderTree>(name)
    }

    /// Read a [`TH1D`](crate::TH1D) histogram from `name` relative to this directory.
    pub fn get_th1d(&mut self, name: &str) -> crate::Result<crate::TH1D> {
        self.get::<crate::TH1D>(name)
    }

    /// Write an object of type `T` at `name` relative to this directory.
    pub fn put<T: WritableObject>(&mut self, name: &str, obj: &T) -> crate::Result<()> {
        if name.is_empty() {
            return obj.write_to_file_in_dir(self.file, &self.path, "");
        }
        let mut full = self.path.clone();
        let (sub_dirs, leaf) = split_object_path(name)?;
        full.extend(sub_dirs);
        obj.write_to_file_in_dir(self.file, &full, leaf)
    }

    /// Write a [`WriterTree`](crate::WriterTree) directly into this directory.
    pub fn write_tree(&mut self, tree: &mut crate::WriterTree<'_>) -> crate::Result<()> {
        tree.write_in_dir(self.file, &self.path, None)
    }
}

pub(crate) fn split_dir_path(path: &str) -> Result<Vec<String>> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Err(Error::NameContainsSlash(path.to_string()));
    }
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(Error::NameContainsSlash(path.to_string()));
        }
        segments.push(seg.to_string());
    }
    Ok(segments)
}

pub(crate) fn split_object_path(path: &str) -> Result<(Vec<String>, &str)> {
    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return Err(Error::NameContainsSlash(path.to_string()));
    }
    let mut parts: Vec<&str> = trimmed.split('/').collect();
    let leaf = match parts.pop() {
        Some(l) => l,
        None => return Err(Error::NameContainsSlash(path.to_string())),
    };
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return Err(Error::NameContainsSlash(path.to_string()));
    }
    let mut dirs = Vec::with_capacity(parts.len());
    for seg in parts {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(Error::NameContainsSlash(path.to_string()));
        }
        dirs.push(seg.to_string());
    }
    Ok((dirs, leaf))
}

mod sealed {
    pub trait Sealed {}
}

/// Marker/dispatch trait for ROOT object types that can be read from a
/// [`RootFile`] via [`RootFile::get`].
pub trait ReadableObject: Sized + sealed::Sealed {
    #[doc(hidden)]
    fn read_from_file(file: &mut RootFile, name: &str) -> crate::Result<Self>;
    #[doc(hidden)]
    fn read_from_file_in_dir(
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<Self>;
}

/// Marker/dispatch trait for ROOT object types that can be written to a
/// [`RootFile`] via [`RootFile::put`].
pub trait WritableObject: sealed::Sealed {
    #[doc(hidden)]
    fn write_to_file(&self, file: &mut RootFile, name: &str) -> crate::Result<()>;
    #[doc(hidden)]
    fn write_to_file_in_dir(
        &self,
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<()>;
}

impl sealed::Sealed for ReaderTree {}

impl ReadableObject for ReaderTree {
    fn read_from_file(file: &mut RootFile, name: &str) -> crate::Result<Self> {
        let objet = file.get_object(name)?;
        Self::from_boxed(file, name, objet)
    }

    fn read_from_file_in_dir(
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<Self> {
        let objet = file.get_object_in_dir(dir_path, name)?;
        Self::from_boxed(file, name, objet)
    }
}

impl ReaderTree {
    fn from_boxed(
        file: &RootFile,
        name: &str,
        objet: Box<dyn FactoryItemRead>,
    ) -> crate::Result<Self> {
        let actual_class = objet.class().to_string();
        let mut objet: ReaderTree =
            *objet
                .downcast::<ReaderTree>()
                .map_err(|_| Error::KeyClassMismatch {
                    key: name.to_string(),
                    key_class: actual_class,
                    obj_class: "TTree".to_string(),
                })?;

        objet.set_reader(Some(file.reader()?.clone()));
        objet.set_streamer_info(file.sinfos.clone());
        Ok(objet)
    }
}

impl sealed::Sealed for crate::TH1D {}

impl ReadableObject for crate::TH1D {
    fn read_from_file(file: &mut RootFile, name: &str) -> crate::Result<Self> {
        let objet = file.get_object(name)?;
        Self::from_boxed(name, objet)
    }

    fn read_from_file_in_dir(
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<Self> {
        let objet = file.get_object_in_dir(dir_path, name)?;
        Self::from_boxed(name, objet)
    }
}

impl crate::TH1D {
    fn from_boxed(name: &str, objet: Box<dyn FactoryItemRead>) -> crate::Result<Self> {
        let actual_class = objet.class().to_string();
        let objet = objet
            .downcast::<crate::TH1D>()
            .map_err(|_| Error::KeyClassMismatch {
                key: name.to_string(),
                key_class: actual_class,
                obj_class: "TH1D".to_string(),
            })?;
        Ok(*objet)
    }
}

impl WritableObject for crate::TH1D {
    fn write_to_file(&self, file: &mut RootFile, name: &str) -> crate::Result<()> {
        file.put_object(name, self)?;
        if self.has_labels()
            && let Ok(si) = try_streamer_info("TObjString", rvers::OBJ_STRING)
        {
            file.add_streamer_info(si);
        }
        Ok(())
    }

    fn write_to_file_in_dir(
        &self,
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<()> {
        file.put_object_in_dir(dir_path, name, self)?;
        if self.has_labels()
            && let Ok(si) = try_streamer_info("TObjString", rvers::OBJ_STRING)
        {
            file.add_streamer_info(si);
        }
        Ok(())
    }
}

#[derive(Default, Clone, Debug)]
pub(crate) struct RootFileStreamerInfoContext {
    list: Rc<Vec<StreamerInfo>>,
}

impl RootFileStreamerInfoContext {
    pub(crate) fn new() -> Self {
        Self {
            list: Rc::new(Vec::new()),
        }
    }

    pub(crate) fn push(&mut self, info: StreamerInfo) {
        // `StreamerInfo` implements `Clone`, so clone-on-write is safe when
        // another clone of this context shares the `Rc` (no panic, no aliasing).
        Rc::make_mut(&mut self.list).push(info);
    }

    fn extend(&mut self, infos: Vec<StreamerInfo>) {
        // See `push`: `Rc::make_mut` clones the inner `Vec` when shared.
        Rc::make_mut(&mut self.list).extend(infos);
    }

    pub(crate) fn list(&self) -> &Rc<Vec<StreamerInfo>> {
        &self.list
    }

    pub(crate) fn get(&self, name: &str) -> Option<&StreamerInfo> {
        self.list()
            .iter()
            .rev()
            .find(|&streamer| streamer.name() == name)
    }
}

impl StreamerInfoContext for RootFileStreamerInfoContext {
    fn streamer_info(&self, name: &str, _version: i32) -> Option<&StreamerInfo> {
        if self.list.is_empty() {
            return None;
        }

        for si in self.list.iter() {
            if si.name() == name {
                return Some(si);
            }
        }

        if name.find('<').is_some() {
            // Template streamer info (e.g. `vector<T>`) has no single
            // registered record: resolve each instantiation explicitly
            // instead of panicking on the missing name.
            return None;
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::{RootFile, RootFileReader, RootFileStreamerInfoContext};
    use crate::Compression;
    use crate::rbytes::StreamerInfoContext;
    use crate::rdict::StreamerInfo;
    use crate::riofs::Error;
    use std::io::ErrorKind;

    /// `RootFile::write_streamer_info` must return a clean `Err` — not
    /// panic — when the file header already carries a non-zero `seek_info`
    /// (i.e. a StreamerInfo record was already written): overwriting it is
    /// unsupported, and the error must use an existing `riofs::Error`
    /// variant (`Error::Io` wrapping an `ErrorKind::Unsupported` io error).
    #[test]
    fn write_streamer_info_with_existing_seek_info_returns_err() {
        // Temporary file (cleaned up below); the writer must never reach
        // the disk in this code path, but `RootFile::create` needs one.
        let path = std::env::temp_dir().join("oxyroot_test_write_streamer_info_seek_info.root");

        // Build a temporary RootFile with a non-zero private header field
        // (the child test module can access `header.seek_info` directly).
        let mut f = RootFile::create(&path).expect("create temp RootFile");
        f.header.seek_info = 12345;

        // The guard must fire before any writing happens: call the private
        // method directly and assert the explicit Err, not a panic.
        let err = f.write_streamer_info().unwrap_err();
        match err {
            Error::Io(io) => assert_eq!(
                io.kind(),
                ErrorKind::Unsupported,
                "expected ErrorKind::Unsupported, got {:?}",
                io.kind()
            ),
            other => panic!("expected Error::Io, got {:?}", other),
        }

        // Clean up the temporary file (both possible paths).
        drop(f);
        let _ = std::fs::remove_file(&path);
    }

    /// Pushing into a `RootFileStreamerInfoContext` that has clones must not
    /// panic: `Rc::make_mut` clones the shared inner `Vec` instead of
    /// failing on `Rc::get_mut`.
    #[test]
    fn streamer_info_context_push_with_clone_does_not_panic() {
        let mut ctx = RootFileStreamerInfoContext::new();
        let mut cloned = ctx.clone();

        // Push on the clone while the original still shares the `Rc`.
        cloned.push(StreamerInfo::new("A", 0, 1));
        assert_eq!(cloned.list().len(), 1);
        // The original must be unaffected (copy-on-write).
        assert_eq!(ctx.list().len(), 0);

        // Push on the original while the clone exists too.
        ctx.push(StreamerInfo::new("B", 0, 1));
        assert_eq!(ctx.list().len(), 1);
        assert_eq!(cloned.list().len(), 1);
    }

    /// Reading from an uninitialized (default) `RootFileReader` must return
    /// an Err instead of panicking on `.expect("ERROR")`.
    #[test]
    fn root_file_reader_default_read_at_returns_error() {
        let mut reader = RootFileReader::default();
        let err = reader.read_at(0, 4).unwrap_err();
        assert!(
            matches!(err, crate::riofs::Error::FileIsNotOpened),
            "expected FileIsNotOpened, got {err:?}"
        );
    }

    /// Regression test for FD exhaustion (`TooManyOpenFiles`): cloning a
    /// `RootFileReader` must share the underlying `BufReader<File>` handle via
    /// `Rc<RefCell<..>>` instead of opening a new OS file handle per clone.
    #[test]
    fn root_file_reader_clone_shares_fd() {
        // Path relative to the oxyroot crate directory (CWD for `cargo test -p oxyroot --lib`).
        let mut reader =
            RootFileReader::new("examples/from_uproot/data/simple.root").expect("open test file");

        // Sanity: a ROOT file starts with the magic bytes b"root".
        let magic = reader.read_at(0, 4).expect("read_at(0, 4)");
        assert_eq!(&magic, b"root");

        // Clone 2048 times: with a per-clone `File::open` this would exceed a
        // typical `ulimit -n` of 1024 and raise `TooManyOpenFiles`.
        let clones: Vec<RootFileReader> = (0..2048).map(|_| reader.clone()).collect();
        assert_eq!(clones.len(), 2048);

        // One original + 2048 clones must all share the very same `BufReader`.
        assert_eq!(
            std::rc::Rc::strong_count(reader.reader.as_ref().unwrap()),
            2049
        );

        // Clones must still be able to read valid data.
        let first_magic = clones[0].clone().read_at(0, 4).expect("first clone read");
        assert_eq!(&first_magic, b"root");

        let last_magic = clones[2047].clone().read_at(0, 4).expect("last clone read");
        assert_eq!(&last_magic, b"root");
    }

    /// `RootFile::set_compression` and `RootFile::create_with_compression` must
    /// return `Err(Error::Compression(InvalidCompressionLevel(_)))` when given
    /// a level outside `1..=9`, leaving the current setting (and the filesystem)
    /// untouched. Valid `Compression` variants update both `compression()` and
    /// `raw_compression()`, while unknown raw header codes yield `compression() == None`.
    #[test]
    fn compression_api_validation_and_getters() {
        let mut f = RootFile::default();
        assert_eq!(f.raw_compression(), 0);
        assert_eq!(f.compression(), Some(Compression::None));

        for bad in [
            Compression::Zlib(0),
            Compression::Zlib(10),
            Compression::Lzma(0),
            Compression::Lz4(10),
            Compression::Zstd(0),
            Compression::Zstd(255),
        ] {
            let err = f.set_compression(bad).unwrap_err();
            assert!(
                matches!(
                    err,
                    crate::Error::Compression(crate::CompressionError::InvalidCompressionLevel(_))
                ),
                "{bad:?} -> {err:?}"
            );
            assert_eq!(f.raw_compression(), 0);
            assert_eq!(f.compression(), Some(Compression::None));
        }

        for (comp, expected_raw) in [
            (Compression::None, 0),
            (Compression::Zlib(1), 101),
            (Compression::Zlib(9), 109),
            (Compression::Lzma(7), 207),
            (Compression::Lz4(4), 404),
            (Compression::Zstd(5), 505),
        ] {
            f.set_compression(comp).unwrap();
            assert_eq!(f.compression(), Some(comp));
            assert_eq!(f.raw_compression(), expected_raw);
        }

        // Legacy/unknown header codes return None from compression() while preserving raw_compression()
        for unknown in [305, 601] {
            f.header.compression = unknown;
            assert_eq!(f.compression(), None);
            assert_eq!(f.raw_compression(), unknown);
        }

        // create_with_compression validates before creating a file on disk
        let bad_path = std::env::temp_dir().join(format!(
            "oxyroot_test_invalid_comp_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&bad_path);
        let err = match RootFile::create_with_compression(&bad_path, Compression::Zstd(20)) {
            Ok(_) => panic!("invalid compression level must fail"),
            Err(e) => e,
        };
        assert!(matches!(
            err,
            crate::Error::Compression(crate::CompressionError::InvalidCompressionLevel(20))
        ));
        assert!(
            !bad_path.exists(),
            "invalid compression must not create file"
        );
    }

    #[test]
    fn keys_returns_key_info_metadata() {
        let f = RootFile::open("examples/from_uproot/data/simple.root").expect("open simple.root");
        let keys = f.keys();
        assert_eq!(keys.len(), 1);
        let k = &keys[0];
        assert_eq!(k.name(), "tree");
        assert_eq!(k.class(), "TTree");
        assert_eq!(k.cycle(), 1);
        assert!(k.obj_len() > 0);
        assert!(k.n_bytes() > 0);
    }

    #[test]
    fn drop_finalizes_writable_root_file() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_drop_finalize_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        {
            let mut f = RootFile::create(&path).expect("create temp RootFile");
            let mut h = crate::TH1D::new("hd", "Dropped", 3, 0.0, 3.0);
            h.fill(0.5);
            h.fill_weight(2.5, 2.0);
            h.write(&mut f).expect("write hist");
            // Intentionally drop `f` without calling `close()` or `finish()`.
        }

        {
            let mut f = RootFile::open(&path).expect("reopen auto-finalized file");
            let h = f.get_th1d("hd").expect("read hist back");
            assert_eq!(h.values(), &[1.0, 0.0, 2.0]);
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn close_is_idempotent_and_finish_consumes_writer() {
        let pid = std::process::id();
        let path_close = std::env::temp_dir().join(format!("oxyroot_test_close_idem_{pid}.root"));
        let path_finish = std::env::temp_dir().join(format!("oxyroot_test_finish_{pid}.root"));
        let _ = std::fs::remove_file(&path_close);
        let _ = std::fs::remove_file(&path_finish);

        // Idempotent close() and error on writing after close
        {
            let mut f = RootFile::create(&path_close).expect("create");
            let mut h = crate::TH1D::new("h1", "H1", 2, 0.0, 2.0);
            h.fill(0.5);
            h.write(&mut f).expect("write before close");
            f.close().expect("first close");
            f.close().expect("second close must be idempotent");

            let err = h.write(&mut f).unwrap_err();
            assert!(
                matches!(err, crate::Error::InvalidFileMode(_)),
                "expected InvalidFileMode after close, got {err:?}"
            );
        }

        // finish() consumes writer and persists data
        {
            let mut f = RootFile::create(&path_finish).expect("create");
            let mut h = crate::TH1D::new("hf", "Finished", 2, 0.0, 2.0);
            h.fill(1.5);
            h.write(&mut f).expect("write");
            f.finish().expect("finish");
        }
        {
            let mut f = RootFile::open(&path_finish).expect("reopen finished file");
            assert_eq!(f.get_th1d("hf").unwrap().values(), &[0.0, 1.0]);
        }

        // close() on read-only file is a no-op returning Ok(())
        {
            let mut ro = RootFile::open("examples/from_uproot/data/simple.root").expect("open ro");
            ro.close().expect("close on read-only file");
        }

        let _ = std::fs::remove_file(&path_close);
        let _ = std::fs::remove_file(&path_finish);
    }

    #[test]
    fn subdirectories_roundtrip_dir_mkdir_paths_cycles_and_collisions() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_subdirs_unit_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        {
            let mut f = RootFile::create(&path).expect("create temp RootFile");

            // mkdir -p semantics + idempotency
            {
                let mut d = f.mkdir("a/b").expect("mkdir a/b");
                assert_eq!(d.name(), "b");
                assert_eq!(d.path(), "a/b");
                let mut h2 = crate::TH1D::new("h2", "Via dir", 2, 0.0, 2.0);
                h2.fill(0.5);
                d.put("h2", &h2).expect("put in dir");
            }
            f.mkdir("a/b").expect("idempotent mkdir a/b");
            f.mkdir("empty").expect("mkdir empty");

            // Hierarchical path put creating missing parents automatically
            let mut h1 = crate::TH1D::new("h1", "Via path", 2, 0.0, 2.0);
            h1.fill(1.5);
            f.put("a/b/h1", &h1).expect("put a/b/h1");
            // Write a second cycle of h1
            h1.fill(0.5);
            f.put("a/b/h1", &h1).expect("put second cycle of a/b/h1");

            // WriterTree via write_in and write_at
            let mut t1 = crate::WriterTree::new("t1");
            t1.new_branch("x", vec![1_i32, 2, 3]);
            {
                let mut da = f.dir("a").expect("dir a");
                t1.write_in(&mut da).expect("write_in dir a");
            }
            let mut t2 = crate::WriterTree::new("ignored_name");
            t2.new_branch("y", vec![4.0_f64, 5.0]);
            t2.write_at(&mut f, "c/d/t2").expect("write_at c/d/t2");

            // Collision: non-directory key used as parent directory
            let err = f.mkdir("a/b/h1/sub").err().expect("collision must fail");
            assert!(
                matches!(
                    err,
                    crate::Error::KeyClassMismatch {
                        ref key_class,
                        ref obj_class,
                        ..
                    } if key_class == "TH1D" && obj_class == "TDirectoryFile"
                ),
                "unexpected collision error: {err:?}"
            );

            f.finish().expect("finish file");
        }

        {
            let mut f = RootFile::open(&path).expect("reopen");
            assert_eq!(f.dir("empty").unwrap().keys().len(), 0);

            {
                let mut da = f.dir("a").expect("dir a");
                let db = da.dir("b").expect("sub dir b");
                assert_eq!(db.name(), "b");
                assert_eq!(db.keys_name(), vec!["h2", "h1", "h1"]);
            }

            // Latest cycle vs explicit cycle ;1
            assert_eq!(f.get_th1d("a/b/h1").unwrap().values(), &[1.0, 1.0]);
            assert_eq!(f.get_th1d("a/b/h1;1").unwrap().values(), &[0.0, 1.0]);
            assert_eq!(f.get_th1d("a/b/h1;2").unwrap().values(), &[1.0, 1.0]);
            assert_eq!(f.get_th1d("a/b/h2").unwrap().values(), &[1.0, 0.0]);

            let t1 = f.get_tree("a/t1").expect("get_tree a/t1");
            assert_eq!(
                t1.branch("x")
                    .unwrap()
                    .as_iter::<i32>()
                    .unwrap()
                    .collect::<Vec<_>>(),
                vec![1, 2, 3]
            );

            let mut dc = f.dir("c").unwrap();
            let mut dd = dc.dir("d").unwrap();
            let t2 = dd.get_tree("t2").expect("get_tree c/d/t2");
            assert_eq!(
                t2.branch("y")
                    .unwrap()
                    .as_iter::<f64>()
                    .unwrap()
                    .collect::<Vec<_>>(),
                vec![4.0, 5.0]
            );

            // Missing directory returns KeyNotFound
            let err = f.dir("missing/dir").err().expect("missing dir must fail");
            assert!(
                matches!(err, crate::Error::KeyNotFound { .. }),
                "expected KeyNotFound, got {err:?}"
            );
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn from_bytes_reads_vec_and_static_slice() {
        let mut disk_file =
            RootFile::open("examples/from_uproot/data/simple.root").expect("open disk file");
        let disk_keys = disk_file.keys();
        let disk_tree = disk_file.get_tree("tree").expect("disk tree");
        let disk_one: Vec<i32> = disk_tree
            .branch("one")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect();
        let disk_two: Vec<f32> = disk_tree
            .branch("two")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect();
        let disk_three: Vec<String> = disk_tree
            .branch("three")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect();

        // Vec<u8>
        let bytes = std::fs::read("examples/from_uproot/data/simple.root").expect("read bytes");
        let mut mem_file = RootFile::from_bytes(bytes).expect("open from Vec<u8>");
        assert_eq!(mem_file.keys().len(), disk_keys.len());
        assert_eq!(mem_file.keys()[0].name(), disk_keys[0].name());
        let mem_tree = mem_file.get_tree("tree").expect("mem tree");
        assert_eq!(
            mem_tree
                .branch("one")
                .unwrap()
                .as_iter::<i32>()
                .unwrap()
                .collect::<Vec<_>>(),
            disk_one
        );
        assert_eq!(
            mem_tree
                .branch("two")
                .unwrap()
                .as_iter::<f32>()
                .unwrap()
                .collect::<Vec<_>>(),
            disk_two
        );
        assert_eq!(
            mem_tree
                .branch("three")
                .unwrap()
                .as_iter::<String>()
                .unwrap()
                .collect::<Vec<_>>(),
            disk_three
        );

        // &'static [u8] via include_bytes!
        static STATIC_BYTES: &[u8] = include_bytes!("../../examples/from_uproot/data/simple.root");
        let mut static_file = RootFile::from_bytes(STATIC_BYTES).expect("open from static slice");
        let static_one: Vec<i32> = static_file
            .get_tree("tree")
            .unwrap()
            .branch("one")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect();
        assert_eq!(static_one, disk_one);
    }

    #[test]
    fn from_reader_tracks_unbuffered_reads_with_tree_hist_and_subdirs() {
        use std::cell::RefCell;
        use std::io::{Cursor, Read, Seek, SeekFrom};
        use std::rc::Rc;

        use super::{Compression, HEADER_EXTRA_LEN, HEADER_LEN};

        struct TrackingReader<R> {
            inner: R,
            read_sizes: Rc<RefCell<Vec<usize>>>,
            seeks: Rc<RefCell<usize>>,
        }

        impl<R: Read> Read for TrackingReader<R> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.read_sizes.borrow_mut().push(buf.len());
                self.inner.read(buf)
            }
        }

        impl<R: Seek> Seek for TrackingReader<R> {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                *self.seeks.borrow_mut() += 1;
                self.inner.seek(pos)
            }
        }

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_from_reader_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        {
            let mut f = RootFile::create_with_compression(&path, Compression::Zlib(3))
                .expect("create compressed file");

            let mut hist = crate::TH1D::new("h1", "Memory Hist", 3, 0.0, 3.0);
            hist.fill(0.5);
            hist.fill_weight(2.5, 4.0);
            f.put("sub/nested/h1", &hist).expect("put nested hist");

            let mut tree = crate::WriterTree::new("events");
            tree.new_branch("id", vec![10_i32, 20, 30]);
            tree.write_at(&mut f, "sub/events")
                .expect("write nested tree");

            f.finish().expect("finish");
        }

        let raw_bytes = std::fs::read(&path).expect("read generated root file");
        let _ = std::fs::remove_file(&path);

        let read_sizes = Rc::new(RefCell::new(Vec::new()));
        let seeks = Rc::new(RefCell::new(0));

        // Verify Display on RootFileReader::from_reader
        let probe_reader = RootFileReader::from_reader(Cursor::new(Vec::<u8>::new()));
        assert_eq!(probe_reader.to_string(), "<reader>");

        let tracker = TrackingReader {
            inner: Cursor::new(raw_bytes),
            read_sizes: Rc::clone(&read_sizes),
            seeks: Rc::clone(&seeks),
        };

        let mut file = RootFile::from_reader(tracker).expect("open via from_reader");

        // Header read requests exact header length (76 bytes), not BufReader's 8192 bytes.
        assert_eq!(
            read_sizes.borrow()[0],
            (HEADER_LEN + HEADER_EXTRA_LEN) as usize
        );
        assert!(read_sizes.borrow().iter().all(|&sz| sz != 8192));
        assert!(*seeks.borrow() > 0);

        let hist = file.get_th1d("sub/nested/h1").expect("read nested hist");
        assert_eq!(hist.values(), &[1.0, 0.0, 4.0]);

        let tree = file.get_tree("sub/events").expect("read nested tree");
        let ids: Vec<i32> = tree
            .branch("id")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![10, 20, 30]);

        // Underlying reader handle is shared across tree/branch clones without re-opening.
        let inner_reader = file.reader().unwrap();
        assert!(Rc::strong_count(inner_reader.reader.as_ref().unwrap()) >= 1);
    }

    #[test]
    fn from_reader_and_from_bytes_errors() {
        assert!(RootFile::from_bytes(Vec::new()).is_err());
        assert!(RootFile::from_bytes(b"not a root file".as_slice()).is_err());

        let bytes = std::fs::read("examples/from_uproot/data/simple.root").expect("read bytes");
        let mut ro = RootFile::from_reader(std::io::Cursor::new(bytes)).expect("open ro");
        let hist = crate::TH1D::new("h", "H", 2, 0.0, 2.0);
        let err = ro.put("h", &hist).unwrap_err();
        assert!(
            matches!(err, crate::Error::InvalidFileMode(_)),
            "expected InvalidFileMode, got {err:?}"
        );
    }

    /// `RootFileWriter::write_at` without an open writer handle (e.g. the
    /// writer was `Default`-constructed) must return `Err(FileIsNotOpened)`
    /// instead of panicking on `.expect("ERROR")`.
    #[test]
    fn root_file_writer_write_at_without_writer_returns_error() {
        let mut w = super::RootFileWriter::default();
        let err = w.write_at(b"x", 0).unwrap_err();
        assert!(
            matches!(err, Error::FileIsNotOpened),
            "expected FileIsNotOpened, got {err:?}"
        );
    }

    /// `RootFile::set_end` with an empty free-segment span list must return
    /// `Err(Format(_))` instead of `panic!("self.spans.len()")`.
    #[test]
    fn set_end_empty_spans_returns_format_error() {
        let path = std::env::temp_dir().join("oxyroot_test_set_end_empty_spans.root");
        let mut f = RootFile::create(&path).expect("create temp RootFile");
        f.spans.vec().clear();

        let err = f.set_end(1024).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Format, got {err:?}"
        );

        drop(f);
        let _ = std::fs::remove_file(&path);
    }

    /// `RootFileStreamerInfoContext::streamer_info` must return `None` —
    /// not `todo!()` — when the requested name contains `<` (a template
    /// type such as `vector<UnknownType>`). The context is seeded with a
    /// non-matching streamer so the template branch is actually reached
    /// (an empty list returns `None` before it).
    #[test]
    fn streamer_info_context_unknown_template_returns_none() {
        let mut ctx = RootFileStreamerInfoContext::new();
        ctx.push(StreamerInfo::new("Other", 0, 1));

        assert!(ctx.streamer_info("vector<UnknownType>", -1).is_none());
        assert!(ctx.streamer_info("Other", -1).is_some());
        assert!(ctx.streamer_info("Missing", -1).is_none());
    }
}
