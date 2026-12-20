use crate::riofs::file::paths::{split_dir_path, split_object_path};
use crate::riofs::file::root::RootFile;
use crate::riofs::file::traits::{ReadableObject, WritableObject};
use crate::riofs::key::KeyInfo;
use crate::root::traits::Named;
use crate::rtree::tree::reader::ReaderTree;

/// Handle to a ROOT subdirectory (`TDirectoryFile`) inside a [`RootFile`].
///
/// Obtained via [`RootFile::dir`] (existing subdirectory), [`RootFile::mkdir`]
/// (create if missing), [`Directory::dir`], or [`Directory::mkdir`].
pub struct Directory<'a> {
    pub(crate) file: &'a mut RootFile,
    pub(crate) path: Vec<String>,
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
