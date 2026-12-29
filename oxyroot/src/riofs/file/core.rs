use std::io::{Read, Seek};
use std::path::Path;

use log::trace;

use crate::rbytes::Marshaler;
use crate::rbytes::wbuffer::WBuffer;
use crate::rcompress::Compression;
use crate::riofs::blocks::{FreeList, FreeSegments};
use crate::riofs::consts;
use crate::riofs::dir::TDirectoryFile;
use crate::riofs::file::header::RootFileHeader;
use crate::riofs::file::io::{RootFileInner, RootFileReader, RootFileWriter};
use crate::riofs::file::root::RootFile;
use crate::riofs::file::streamer_ctx::RootFileStreamerInfoContext;
use crate::riofs::key::Key;
use crate::root::traits::Named;
use crate::rvers;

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
            big_file_threshold: consts::kStartBigFile,
        };

        f.read_header()?;

        Ok(f)
    }

    /// Open a local `.root` file for reading using lock-free positional OS reads on
    /// [`File`](std::fs::File).
    ///
    /// To read from an in-memory buffer or a custom [`Read`] + [`Seek`] + [`Send`] source, use
    /// [`RootFile::from_bytes`] or [`RootFile::from_reader`].
    pub fn open<P>(path: P) -> crate::Result<Self>
    where
        P: AsRef<Path>,
    {
        Self::open_with_reader(RootFileReader::new(path)?)
    }

    /// Open a `.root` stream from any [`Read`] + [`Seek`] + [`Send`] source for reading.
    ///
    /// This constructor does **not** wrap `reader` in a [`BufReader`](std::io::BufReader),
    /// so callers keep full control over buffering (e.g. avoiding extra read-ahead on
    /// HTTP/XRootD range readers; wrap slow unbuffered sources in
    /// [`BufReader::new`](std::io::BufReader::new) yourself if needed). Concurrent reads
    /// are serialized through an internal [`Mutex`](std::sync::Mutex).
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
        R: Read + Seek + Send + 'static,
    {
        Self::open_with_reader(RootFileReader::from_reader(reader))
    }

    /// Open a `.root` file directly from an in-memory byte container (`Vec<u8>`,
    /// `&'static [u8]` such as `include_bytes!`, `Arc<[u8]>`, `Box<[u8]>`, etc.).
    ///
    /// Reads are performed lock-free directly from the backing slice.
    ///
    /// # Example
    ///
    /// ```rust
    /// use oxyroot::RootFile;
    ///
    /// let bytes = std::fs::read("examples/from_uproot/data/simple.root")?;
    /// let mut file = RootFile::from_bytes(bytes)?;
    /// let vals: Vec<i32> = file.get_tree("tree")?.branch("one").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;
    /// assert_eq!(vals, vec![1, 2, 3, 4]);
    /// # Ok::<(), oxyroot::Error>(())
    /// ```
    pub fn from_bytes<B>(bytes: B) -> crate::Result<Self>
    where
        B: AsRef<[u8]> + Send + Sync + 'static,
    {
        Self::open_with_reader(RootFileReader::from_bytes(bytes))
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
    /// Files automatically promote to 64-bit offsets (`kStartBigFile`,
    /// `fVersion >= 1_000_000`, `fUnits = 8`) when they exceed 2 GiB, matching
    /// ROOT, uproot, and groot.
    ///
    /// Validates `compression` before creating the file on disk so an invalid
    /// compression level leaves no partial file behind.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::InvalidCompressionLevel`]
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
            big_file_threshold: consts::kStartBigFile,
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
    /// Returns [`crate::Error::InvalidCompressionLevel`]
    /// if the compression level is not in `1..=9`.
    pub fn set_compression(&mut self, compression: Compression) -> crate::Result<()> {
        self.header.compression = compression.to_root_code()?;
        Ok(())
    }
}
