use crate::riofs::blocks::FreeList;
use crate::riofs::dir::TDirectoryFile;
use crate::riofs::file::header::RootFileHeader;
use crate::riofs::file::io::RootFileInner;
use crate::riofs::file::streamer_ctx::RootFileStreamerInfoContext;

/// Rust equivalent of [`TFile`](https://root.cern/doc/master/classTFile.html).
///
/// Construct a reader with [`RootFile::open`], [`RootFile::from_reader`], or
/// [`RootFile::from_bytes`] (then read keys via [`RootFile::get_tree`],
/// [`RootFile::get_th1d`], or [`RootFile::get`]), or construct a writer with
/// [`RootFile::create`] or [`RootFile::create_with_compression`] (files
/// automatically promote to 64-bit offsets past 2 GiB; configure compression
/// with [`RootFile::set_compression`], write objects via
/// [`WriterTree::write`](crate::WriterTree::write),
/// [`TreeFiller`](crate::TreeFiller), [`DynamicTreeFiller`](crate::DynamicTreeFiller),
/// or [`RootFile::put`], and finalize
/// with [`RootFile::close`] or [`RootFile::finish`]). Dropping a writable `RootFile`
/// also performs best-effort finalization, though calling `close` or `finish` explicitly
/// is recommended to observe I/O errors.
pub struct RootFile {
    pub(crate) inner: RootFileInner,
    pub(crate) header: RootFileHeader,
    pub(crate) spans: FreeList,
    pub(crate) sinfos: RootFileStreamerInfoContext,
    pub(crate) dir: TDirectoryFile,
    pub(crate) id: String,
    pub(crate) closed: bool,
    pub(crate) big_file_threshold: i64,
}

impl Default for RootFile {
    fn default() -> Self {
        Self {
            inner: RootFileInner::default(),
            header: RootFileHeader::default(),
            spans: FreeList::default(),
            sinfos: RootFileStreamerInfoContext::default(),
            dir: TDirectoryFile::default(),
            id: String::new(),
            closed: false,
            big_file_threshold: crate::riofs::consts::kStartBigFile,
        }
    }
}

impl Drop for RootFile {
    fn drop(&mut self) {
        if !self.closed && matches!(self.inner, RootFileInner::Writer(_)) {
            let _ = self.close();
        }
    }
}
