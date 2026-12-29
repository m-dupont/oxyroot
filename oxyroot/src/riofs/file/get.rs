use crate::rcompress::Compression;
use crate::riofs::Result;
use crate::riofs::dir::TDirectoryFile;
use crate::riofs::file::dir::Directory;
use crate::riofs::file::paths::{split_dir_path, split_object_path};
use crate::riofs::file::root::RootFile;
use crate::riofs::file::traits::{ReadableObject, WritableObject};
use crate::riofs::key::KeyInfo;
use crate::root::traits::Named;
use crate::rtree::tree::reader::ReaderTree;
use crate::rtypes::FactoryItemRead;

impl RootFile {
    pub(crate) fn get_object(&mut self, name: &str) -> Result<Box<dyn FactoryItemRead>> {
        let (dir_segments, leaf_name) = split_object_path(name)?;
        self.get_object_in_dir(&dir_segments, leaf_name)
    }

    pub(crate) fn get_object_in_dir(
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

    pub(crate) fn big_file_threshold(&self) -> i64 {
        self.big_file_threshold
    }

    pub(crate) fn is_big_file(&self) -> bool {
        self.end() > self.big_file_threshold
    }

    /// True when newly created keys must use 64-bit offsets (`rvers += 1000`, `key_len += 8`).
    pub(crate) fn use_big_keys(&self) -> bool {
        self.is_big_file() || self.dir_info().is_big_file()
    }

    #[cfg(test)]
    pub(crate) fn set_big_file_threshold(&mut self, threshold: i64) {
        self.big_file_threshold = threshold;
    }

    pub(crate) fn title(&self) -> &str {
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
