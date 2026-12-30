use std::marker::PhantomData;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::error::{Error, TypeMismatchError};
use crate::{ReadFromTree, ReaderTree, RootFile, UnmarshalerInto};

/// Maximum number of entries pulled into a single window buffer per step in
/// [`Chain`] iterators. Normal 32 KiB ROOT baskets contain far fewer entries,
/// so windows align cleanly on `fBasketEntry` boundaries and each basket is
/// read and decompressed once while keeping RAM bounded.
const MAX_CHAIN_WINDOW: u64 = 65_536;

/// Lazy multi-file reader for a `TTree` split across several `.root` files
/// (Rust equivalent of ROOT's `TChain` / `uproot.iterate`).
///
/// Unlike opening every file upfront with [`RootFile::open`], `Chain` keeps
/// **at most one file open at a time** so it can safely scan datasets made of
/// thousands of files without exhausting OS file descriptors.
///
/// Use [`Chain::iter_branch`] / [`Chain::iter_rows`] to stream all entries
/// lazily without pre-scanning every file, or [`Chain::iter_branch_range`] /
/// [`Chain::iter_rows_range`] to jump directly to a global `[start..end)` entry
/// range while skipping files outside the range completely.
///
/// Schema consistency (`item_type_name`) is checked when moving from one file
/// to the next; mismatches yield [`Error::TypeMismatch`].
///
/// ```rust
/// use oxyroot::Chain;
///
/// let mut chain = Chain::new(
///     ["examples/from_uproot/data/simple.root", "examples/from_uproot/data/simple.root"],
///     "tree",
/// );
/// assert_eq!(chain.entries()?, 8);
///
/// let values: Vec<i32> = chain
///     .iter_branch::<i32>("one")?
///     .collect::<oxyroot::Result<_>>()?;
/// assert_eq!(values, vec![1, 2, 3, 4, 1, 2, 3, 4]);
///
/// let slice: Vec<i32> = chain
///     .iter_branch_range::<i32>("one", 3..6)?
///     .collect::<oxyroot::Result<_>>()?;
/// assert_eq!(slice, vec![4, 1, 2]);
/// # Ok::<(), oxyroot::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Chain {
    paths: Vec<PathBuf>,
    tree_name: String,
    /// Cached per-file entry counts, populated lazily by [`Chain::entries`] or
    /// range iterators. Cleared whenever [`Chain::add`] appends a new path.
    entry_counts: Option<Vec<u64>>,
}

impl Chain {
    /// Create a new lazy `Chain` over `paths` reading the tree named `tree_name`.
    ///
    /// No I/O is performed at construction time.
    pub fn new<I, P>(paths: I, tree_name: impl Into<String>) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<PathBuf>,
    {
        Self {
            paths: paths.into_iter().map(Into::into).collect(),
            tree_name: tree_name.into(),
            entry_counts: None,
        }
    }

    /// Append another `.root` file to this chain (equivalent to `TChain::Add`).
    ///
    /// Invalidates any cached entry counts from a previous [`Chain::entries`]
    /// call.
    pub fn add(&mut self, path: impl Into<PathBuf>) -> &mut Self {
        self.paths.push(path.into());
        self.entry_counts = None;
        self
    }

    /// Return the list of file paths currently registered in this chain.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Return the name of the `TTree` read from each file.
    pub fn tree_name(&self) -> &str {
        &self.tree_name
    }

    /// Return the total number of entries across all files in the chain.
    ///
    /// Scans each file header one at a time on the first call and caches the
    /// per-file counts for subsequent calls and range iterations.
    pub fn entries(&mut self) -> crate::Result<u64> {
        let counts = self.ensure_entry_counts()?;
        Ok(counts.iter().copied().sum())
    }

    /// Stream all entries of branch `name` across every file in the chain.
    ///
    /// Keeps at most one file open at a time and checks that `name` has the
    /// same C++ item type in every file (including 0-entry files).
    pub fn iter_branch<T>(
        &self,
        name: &str,
    ) -> crate::Result<impl Iterator<Item = crate::Result<T>> + '_>
    where
        T: UnmarshalerInto<Item = T> + 'static,
    {
        let plan = (0..self.paths.len())
            .map(|file_idx| (file_idx, FileRange::Full))
            .collect();
        Ok(ChainBranchIter::new(
            &self.paths,
            &self.tree_name,
            name.to_string(),
            plan,
        ))
    }

    /// Stream entries of branch `name` in the global entry range `start..end`.
    ///
    /// Scans per-file entry counts once (if not already cached) and skips
    /// files that do not overlap `range` completely. Out-of-bounds `end`
    /// values are clamped to the total entry count.
    pub fn iter_branch_range<T>(
        &mut self,
        name: &str,
        range: Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<T>> + '_>
    where
        T: UnmarshalerInto<Item = T> + 'static,
    {
        let plan = self.plan_range(range)?;
        Ok(ChainBranchIter::new(
            &self.paths,
            &self.tree_name,
            name.to_string(),
            plan,
        ))
    }

    /// Stream all rows across every file in the chain into a [`ReadFromTree`]
    /// struct (typically derived with `#[derive(ReadFromTree)]`).
    ///
    /// Keeps at most one file open at a time.
    pub fn iter_rows<R>(&self) -> crate::Result<impl Iterator<Item = crate::Result<R>> + '_>
    where
        R: for<'a> ReadFromTree<'a> + 'static,
    {
        let plan = (0..self.paths.len())
            .map(|file_idx| (file_idx, FileRange::Full))
            .collect();
        Ok(ChainRowsIter::new(&self.paths, &self.tree_name, plan))
    }

    /// Stream rows in the global entry range `start..end` into a
    /// [`ReadFromTree`] struct.
    ///
    /// Scans per-file entry counts once (if not already cached) and skips
    /// files that do not overlap `range` completely.
    pub fn iter_rows_range<R>(
        &mut self,
        range: Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<R>> + '_>
    where
        R: for<'a> ReadFromTree<'a> + 'static,
    {
        let plan = self.plan_range(range)?;
        Ok(ChainRowsIter::new(&self.paths, &self.tree_name, plan))
    }

    fn ensure_entry_counts(&mut self) -> crate::Result<&[u64]> {
        if self.entry_counts.is_none() {
            let mut counts = Vec::with_capacity(self.paths.len());
            for path in &self.paths {
                let mut file = RootFile::open(path)?;
                let tree = file.get_tree(&self.tree_name)?;
                counts.push(tree.entries().max(0) as u64);
            }
            self.entry_counts = Some(counts);
        }
        Ok(self.entry_counts.as_deref().unwrap_or(&[]))
    }

    fn plan_range(&mut self, range: Range<u64>) -> crate::Result<Vec<(usize, FileRange)>> {
        if range.start >= range.end || self.paths.is_empty() {
            return Ok(Vec::new());
        }
        let counts = self.ensure_entry_counts()?;
        let mut plan = Vec::new();
        let mut offset = 0_u64;
        for (idx, &count) in counts.iter().enumerate() {
            let file_end = offset.saturating_add(count);
            let overlap_start = range.start.max(offset);
            let overlap_end = range.end.min(file_end);
            if overlap_start < overlap_end {
                plan.push((
                    idx,
                    FileRange::Slice((overlap_start - offset)..(overlap_end - offset)),
                ));
            }
            offset = file_end;
            if offset >= range.end {
                break;
            }
        }
        Ok(plan)
    }
}

enum FileRange {
    Full,
    Slice(Range<u64>),
}

fn open_tree(path: &Path, tree_name: &str) -> crate::Result<ReaderTree> {
    let mut file = RootFile::open(path)?;
    file.get_tree(tree_name)
}

fn resolve_file_range(range: &FileRange, total: u64) -> (u64, u64) {
    match range {
        FileRange::Full => (0, total),
        FileRange::Slice(r) => (r.start.min(total), r.end.min(total)),
    }
}

fn next_window_end(bounds: &[i64], start: u64, end: u64) -> u64 {
    if start >= end {
        return start;
    }
    let capped = start.saturating_add(MAX_CHAIN_WINDOW).min(end);
    if let Some(next_bound) = bounds
        .iter()
        .copied()
        .filter(|&b| b >= 0)
        .map(|b| b as u64)
        .find(|&b| b > start && b <= end)
        && next_bound - start <= MAX_CHAIN_WINDOW
    {
        return next_bound;
    }
    capped
}

struct ChainBranchIter<'c, T> {
    paths: &'c [PathBuf],
    tree_name: &'c str,
    branch_name: String,
    plan: std::vec::IntoIter<(usize, FileRange)>,
    current_tree: Option<ReaderTree>,
    current_pos: u64,
    current_end: u64,
    current_buf: std::vec::IntoIter<crate::Result<T>>,
    expected_type: Option<String>,
    stopped: bool,
    _marker: PhantomData<fn() -> T>,
}

impl<'c, T> ChainBranchIter<'c, T>
where
    T: UnmarshalerInto<Item = T> + 'static,
{
    fn new(
        paths: &'c [PathBuf],
        tree_name: &'c str,
        branch_name: String,
        plan: Vec<(usize, FileRange)>,
    ) -> Self {
        Self {
            paths,
            tree_name,
            branch_name,
            plan: plan.into_iter(),
            current_tree: None,
            current_pos: 0,
            current_end: 0,
            current_buf: Vec::new().into_iter(),
            expected_type: None,
            stopped: false,
            _marker: PhantomData,
        }
    }

    fn advance_file(&mut self) -> crate::Result<bool> {
        let Some((file_idx, file_range)) = self.plan.next() else {
            return Ok(false);
        };
        let Some(path) = self.paths.get(file_idx) else {
            return Ok(false);
        };
        let tree = open_tree(path, self.tree_name)?;
        let branch = tree
            .branch(&self.branch_name)
            .ok_or_else(|| Error::BranchNotFound {
                name: self.branch_name.clone(),
            })?;
        let actual_type = branch.item_type_name();
        if let Some(expected) = &self.expected_type {
            if expected != &actual_type {
                return Err(Error::TypeMismatch(Box::new(TypeMismatchError {
                    given: actual_type,
                    expected: expected.clone(),
                })));
            }
        } else {
            self.expected_type = Some(actual_type);
        }

        // Validate target Rust type `T` upfront even on 0-entry files.
        let _ = branch.as_iter_range::<T>(0..0)?;

        let total = tree.entries().max(0) as u64;
        let (start, end) = resolve_file_range(&file_range, total);
        self.current_pos = start;
        self.current_end = end;
        self.current_tree = (start < end).then_some(tree);
        Ok(true)
    }

    fn fill_next_window(&mut self) -> crate::Result<bool> {
        loop {
            if let Some(tree) = self.current_tree.as_ref() {
                if self.current_pos < self.current_end {
                    let branch =
                        tree.branch(&self.branch_name)
                            .ok_or_else(|| Error::BranchNotFound {
                                name: self.branch_name.clone(),
                            })?;
                    let win_end = next_window_end(
                        branch.basket_entry_bounds(),
                        self.current_pos,
                        self.current_end,
                    );
                    let chunk: Vec<crate::Result<T>> = branch
                        .as_iter_range::<T>(self.current_pos..win_end)?
                        .collect();
                    self.current_pos = win_end;
                    if self.current_pos >= self.current_end {
                        // Release the OS file handle as soon as its last window is read.
                        self.current_tree = None;
                    }
                    if !chunk.is_empty() {
                        self.current_buf = chunk.into_iter();
                        return Ok(true);
                    }
                    continue;
                }
                self.current_tree = None;
            }
            if !self.advance_file()? {
                return Ok(false);
            }
        }
    }
}

impl<T> Iterator for ChainBranchIter<'_, T>
where
    T: UnmarshalerInto<Item = T> + 'static,
{
    type Item = crate::Result<T>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stopped {
            return None;
        }
        if let Some(item) = self.current_buf.next() {
            if item.is_err() {
                self.stopped = true;
            }
            return Some(item);
        }
        match self.fill_next_window() {
            Ok(true) => {
                let item = self.current_buf.next()?;
                if item.is_err() {
                    self.stopped = true;
                }
                Some(item)
            }
            Ok(false) => None,
            Err(e) => {
                self.stopped = true;
                Some(Err(e))
            }
        }
    }
}

struct ChainRowsIter<'c, R> {
    paths: &'c [PathBuf],
    tree_name: &'c str,
    plan: std::vec::IntoIter<(usize, FileRange)>,
    current_tree: Option<ReaderTree>,
    current_pos: u64,
    current_end: u64,
    current_buf: std::vec::IntoIter<crate::Result<R>>,
    stopped: bool,
    _marker: PhantomData<fn() -> R>,
}

impl<'c, R> ChainRowsIter<'c, R>
where
    R: for<'a> ReadFromTree<'a> + 'static,
{
    fn new(paths: &'c [PathBuf], tree_name: &'c str, plan: Vec<(usize, FileRange)>) -> Self {
        Self {
            paths,
            tree_name,
            plan: plan.into_iter(),
            current_tree: None,
            current_pos: 0,
            current_end: 0,
            current_buf: Vec::new().into_iter(),
            stopped: false,
            _marker: PhantomData,
        }
    }

    fn advance_file(&mut self) -> crate::Result<bool> {
        let Some((file_idx, file_range)) = self.plan.next() else {
            return Ok(false);
        };
        let Some(path) = self.paths.get(file_idx) else {
            return Ok(false);
        };
        let tree = open_tree(path, self.tree_name)?;
        // Validate branch existence and types upfront even on 0-entry files.
        let _ = R::from_tree_range(&tree, 0..0)?;

        let total = tree.entries().max(0) as u64;
        let (start, end) = resolve_file_range(&file_range, total);
        self.current_pos = start;
        self.current_end = end;
        self.current_tree = (start < end).then_some(tree);
        Ok(true)
    }

    fn fill_next_window(&mut self) -> crate::Result<bool> {
        loop {
            if let Some(tree) = self.current_tree.as_ref() {
                if self.current_pos < self.current_end {
                    let win_end = next_window_end(
                        tree.first_branch_basket_bounds(),
                        self.current_pos,
                        self.current_end,
                    );
                    let chunk: Vec<crate::Result<R>> =
                        R::from_tree_range(tree, self.current_pos..win_end)?.collect();
                    self.current_pos = win_end;
                    if self.current_pos >= self.current_end {
                        self.current_tree = None;
                    }
                    if !chunk.is_empty() {
                        self.current_buf = chunk.into_iter();
                        return Ok(true);
                    }
                    continue;
                }
                self.current_tree = None;
            }
            if !self.advance_file()? {
                return Ok(false);
            }
        }
    }
}

impl<R> Iterator for ChainRowsIter<'_, R>
where
    R: for<'a> ReadFromTree<'a> + 'static,
{
    type Item = crate::Result<R>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stopped {
            return None;
        }
        if let Some(item) = self.current_buf.next() {
            if item.is_err() {
                self.stopped = true;
            }
            return Some(item);
        }
        match self.fill_next_window() {
            Ok(true) => {
                let item = self.current_buf.next()?;
                if item.is_err() {
                    self.stopped = true;
                }
                Some(item)
            }
            Ok(false) => None,
            Err(e) => {
                self.stopped = true;
                Some(Err(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Chain;
    use crate::{Compression, Error, RootFile, WriterTree};
    use std::path::PathBuf;

    struct TempFiles(Vec<PathBuf>);

    impl TempFiles {
        fn new() -> Self {
            Self(Vec::new())
        }

        fn create(&mut self, tag: &str) -> PathBuf {
            let p = std::env::temp_dir().join(format!(
                "oxyroot_chain_test_{tag}_{}.root",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&p);
            self.0.push(p.clone());
            p
        }
    }

    impl Drop for TempFiles {
        fn drop(&mut self) {
            for p in &self.0 {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    fn write_i32_file(path: &PathBuf, vals: &[i32]) {
        let mut f = RootFile::create_with_compression(path, Compression::None).expect("create");
        let mut tree = WriterTree::new("events");
        tree.set_basket_size(256);
        tree.new_branch("id", vals.iter().copied());
        tree.write(&mut f).expect("write");
        f.finish().expect("finish");
    }

    fn write_f64_file(path: &PathBuf, vals: &[f64]) {
        let mut f = RootFile::create_with_compression(path, Compression::None).expect("create");
        let mut tree = WriterTree::new("events");
        tree.new_branch("id", vals.iter().copied());
        tree.write(&mut f).expect("write");
        f.finish().expect("finish");
    }

    #[test]
    fn chain_handles_multiple_files_empty_file_and_ranges() {
        let mut tmp = TempFiles::new();
        let f1 = tmp.create("f1");
        let f2 = tmp.create("f2_empty");
        let f3 = tmp.create("f3");

        let v1: Vec<i32> = (0..100).collect();
        let v3: Vec<i32> = (100..250).collect();
        write_i32_file(&f1, &v1);
        write_i32_file(&f2, &[]);
        write_i32_file(&f3, &v3);

        let mut chain = Chain::new([&f1, &f2], "events");
        chain.add(&f3);
        assert_eq!(chain.paths().len(), 3);
        assert_eq!(chain.tree_name(), "events");
        assert_eq!(chain.entries().expect("entries"), 250);

        let all: Vec<i32> = chain
            .iter_branch::<i32>("id")
            .expect("iter")
            .collect::<crate::Result<_>>()
            .expect("collect");
        assert_eq!(all, (0..250).collect::<Vec<_>>());

        // Range crossing all three files (including the 0-entry middle file).
        let mid: Vec<i32> = chain
            .iter_branch_range::<i32>("id", 80..120)
            .expect("range")
            .collect::<crate::Result<_>>()
            .expect("collect");
        assert_eq!(mid, (80..120).collect::<Vec<_>>());

        // Range skipping file 1 completely and clamping end past total.
        let tail: Vec<i32> = chain
            .iter_branch_range::<i32>("id", 240..999)
            .expect("tail")
            .collect::<crate::Result<_>>()
            .expect("collect");
        assert_eq!(tail, (240..250).collect::<Vec<_>>());

        // Empty range.
        let empty: Vec<i32> = chain
            .iter_branch_range::<i32>("id", 50..50)
            .expect("empty")
            .collect::<crate::Result<_>>()
            .expect("collect");
        assert!(empty.is_empty());
    }

    #[test]
    fn chain_detects_schema_mismatch_and_missing_branch() {
        let mut tmp = TempFiles::new();
        let f1 = tmp.create("mismatch_1");
        let f2 = tmp.create("mismatch_2");
        write_i32_file(&f1, &[1, 2, 3]);
        write_f64_file(&f2, &[4.0, 5.0]);

        let chain = Chain::new([&f1, &f2], "events");
        let err = chain
            .iter_branch::<i32>("id")
            .expect("iter")
            .collect::<crate::Result<Vec<_>>>()
            .unwrap_err();
        assert!(matches!(err, Error::TypeMismatch(_)), "got {err:?}");

        let err = chain
            .iter_branch::<i32>("does_not_exist")
            .expect("iter")
            .collect::<crate::Result<Vec<_>>>()
            .unwrap_err();
        assert!(matches!(err, Error::BranchNotFound { .. }), "got {err:?}");
    }

    #[test]
    fn empty_chain_returns_zero_entries_and_empty_iterators() {
        let mut chain = Chain::new(std::iter::empty::<PathBuf>(), "events");
        assert_eq!(chain.entries().expect("entries"), 0);
        let all: Vec<i32> = chain
            .iter_branch::<i32>("id")
            .expect("iter")
            .collect::<crate::Result<_>>()
            .expect("collect");
        assert!(all.is_empty());
        let ranged: Vec<i32> = chain
            .iter_branch_range::<i32>("id", 0..10)
            .expect("range")
            .collect::<crate::Result<_>>()
            .expect("collect");
        assert!(ranged.is_empty());
    }
}
