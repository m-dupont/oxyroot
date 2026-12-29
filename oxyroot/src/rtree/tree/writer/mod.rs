mod serialization;
#[cfg(test)]
mod tests;

use crate::rdict::StreamerInfo;
use crate::riofs::file::RootFileStreamerInfoContext;
use crate::rtree::branch::wbranch::{WBranch, WBranchOrSplit, WSplitBranch};
use crate::rtree::branch::{DEFAULT_BASKET_SIZE, clamp_basket_size};
use crate::rtree::tree::base::Tree;
use crate::rtree::tree::tio_features::TioFeatures;
use crate::{Marshaler, Named, RootFile, rbase};
use log::trace;

/*
/// Write only Rust equivalent of [`TTree`](https://root.cern/doc/master/classTTree.html)
///
/// Mainly used to create [crate::Branch] with name with a provider of data.
```
use oxyroot::RootFile;
use oxyroot::WriterTree;
let s = "/tmp/simple.root";
let mut file = RootFile::create(s).expect("Can not create file");
let mut tree = WriterTree::new("mytree");
let it = (0..15);
tree.new_branch("it", it);
tree.write(&mut file).expect("Can not write tree");
file.close().expect("Can not close file");
```
 */

/// Context passed to row-mode writers registered by `#[derive(WriteToTree)]`,
/// allowing each field to be written directly into its pre-registered branch
/// without `Rc<RefCell>` channels or `StateCallBack` dispatch.
#[doc(hidden)]
pub struct RowWriteCtx<'a, 'b, 'f> {
    tree_name: &'b str,
    branches: &'b mut [WBranchOrSplit<'a>],
    file: &'f mut RootFile,
    seek_pdir: i64,
    tot_bytes: i64,
    entries: i64,
}

impl<'a, 'b, 'f> RowWriteCtx<'a, 'b, 'f> {
    /// Push a single field value into the branch at `branch_idx`.
    #[inline]
    pub fn push_item<T: Marshaler>(&mut self, branch_idx: usize, item: &T) -> crate::Result<()> {
        let branch = self.branches.get_mut(branch_idx).ok_or_else(|| {
            crate::Error::Format(format!(
                "row writer branch index {branch_idx} out of bounds"
            ))
        })?;
        let nbytes = branch.push_item(item, self.tree_name, self.file, self.seek_pdir)?;
        self.tot_bytes += nbytes as i64;
        Ok(())
    }

    /// Account for one completed row written by this row writer.
    #[inline]
    pub fn record_entry(&mut self) {
        self.entries += 1;
    }
}

type RowWriterFn<'a> = Box<dyn FnMut(&mut RowWriteCtx<'a, '_, '_>) -> crate::Result<()> + 'a>;

pub struct WriterTree<'a> {
    pub(in crate::rtree) tree: Tree<WBranchOrSplit<'a>>,
    callbacks: Vec<Box<dyn FnMut(StateCallBack) + 'a>>,
    row_writers: Vec<RowWriterFn<'a>>,
    row_branch_indices: Vec<usize>,
    /// Default basket size (in bytes) assigned to newly created branches.
    basket_size: i32,
}

/// Default split level used by [`WriterTree::new_branch`] when the provider
/// item is a splittable `#[derive(Marshaler)]` custom struct: the branch is
/// written as a split columnar `TBranchElement` hierarchy (`fSplitLevel = 99`
/// on the parent, ROOT `Unroll` convention).
///
/// [`WriterTree::new_branch`] transparently falls back to the unsplit writer
/// (`split_level = 0`) for every other provider type — a primitive scalar,
/// `String`, `Vec<T>`, `[T; N]` — and for any custom struct carrying a field
/// ROOT's split writer cannot represent (for instance a `Vec<Inner>` whose
/// element struct has a non-splittable field), so no provider type ever
/// panics or errors at branch creation. Pass
/// [`new_branch_with_split`](WriterTree::new_branch_with_split) with
/// `split_level <= 0`, or write through
/// [`new_branch_with_basket_size`](WriterTree::new_branch_with_basket_size)
/// (always unsplit), to force the unsplit layout for a splittable struct.
pub const DEFAULT_SPLIT_LEVEL: i32 = 99;

/// Bounds on the number of entries one [`WBranchOrSplit::write_batch`] round
/// pulls into a branch (the batched write path of
/// [`WriterTree::write_in_dir`]). Scaled from `basket_size` assuming up to
/// 8 bytes per scalar entry so a 256 KiB default basket fills in a single
/// `write_batch` call (`32_768` entries), while a 32 KiB basket stays at
/// `4096` entries. The per-entry flush threshold inside
/// `WBranch::write_batch` still splits the batch across baskets exactly
/// where the per-entry path would.
const MIN_BATCH_ENTRIES: usize = 4096;
const MAX_BATCH_ENTRIES: usize = 32_768;

fn batch_entries_for_basket_size(basket_size: i32) -> usize {
    ((basket_size.max(0) as usize) / 8).clamp(MIN_BATCH_ENTRIES, MAX_BATCH_ENTRIES)
}

/// Argument for callbacks called before and during writing branches. Callbacks are mainly used to
/// monitor the writing process and by the derive [WriteToTree macro](../derive.WriteToTree.html).
#[derive(Debug)]
pub enum StateCallBack {
    Before,
    /// Before writing branches, called once per entry
    Branch(String),
    /// Before writing a branch, called once per entry with name of the branch
    After,
}

impl<'a> WriterTree<'a> {
    /// Create a new WriterTree with a name. The name is used to identify the TTree in the file.
    pub fn new<S>(name: S) -> Self
    where
        S: AsRef<str>,
    {
        Self {
            tree: Tree {
                named: rbase::Named::default()
                    .with_name(name.as_ref().to_string())
                    .with_title(String::new()),
                weight: 1.0,
                scan_field: 25,
                default_entry_offset_len: 1000,
                max_entries: 1000000000000,
                max_entry_loop: 1000000000000,
                auto_save: -300000000,
                auto_flush: -30000000,
                estimate: 1000000,
                branches: Vec::new(),
                sinfos: Some(RootFileStreamerInfoContext::new()),
                ..Default::default()
            },
            callbacks: Vec::new(),
            row_writers: Vec::new(),
            row_branch_indices: Vec::new(),
            basket_size: DEFAULT_BASKET_SIZE,
        }
    }

    pub(crate) fn iobits(&self) -> TioFeatures {
        self.tree.iobits
    }

    /// Register callback to be called before and after writing branches. See [StateCallBack](enum.StateCallBack.html) and
    /// [write](#method.write) method for more information.
    pub fn add_callback<F>(&mut self, f: Box<F>)
    where
        F: FnMut(StateCallBack) + 'a,
    {
        self.callbacks.push(f);
    }

    /// Register a branch driven directly through [`RowWriteCtx::push_item`]
    /// (no iterator, no `Rc<RefCell>`, no `StateCallBack`).
    #[doc(hidden)]
    pub fn add_push_branch<T>(&mut self, name: &str) -> usize
    where
        T: Marshaler + 'a,
    {
        let idx = self.tree.branches.len();
        if let Ok(mut prepared) =
            WSplitBranch::prepare_split_branch::<T>(name, self, DEFAULT_SPLIT_LEVEL)
        {
            let mut streamers = prepared.take_streamers();
            self.register_split_streamers(std::mem::take(&mut streamers));
            let wsplit = WSplitBranch::from_prepared(prepared, std::iter::empty::<T>());
            self.tree
                .branches
                .push(WBranchOrSplit::Split(Box::new(wsplit)));
        } else {
            let wbranchwb = WBranch::new_push::<T>(name, self);
            self.tree
                .branches
                .push(WBranchOrSplit::Unsplit(Box::new(wbranchwb)));
        }
        self.row_branch_indices.push(idx);
        idx
    }

    /// Register a row-mode writer executed during [`WriterTree::write`].
    #[doc(hidden)]
    pub fn add_row_writer<F>(&mut self, f: F)
    where
        F: FnMut(&mut RowWriteCtx<'a, '_, '_>) -> crate::Result<()> + 'a,
    {
        self.row_writers.push(Box::new(f));
    }

    pub(crate) fn add_streamer(&mut self, si: StreamerInfo) {
        let sis = self
            .tree
            .sinfos
            .get_or_insert_with(RootFileStreamerInfoContext::new);
        sis.push(si);
    }

    /// Register the `TStreamerInfo` records buffered by a successful split
    /// branch build (Lot 7c-3).
    ///
    /// A split build collects its streamer infos in a `SplitPreparation`
    /// buffer instead of pushing them straight into the tree, so a build that
    /// fails half-way leaves the tree untouched: [`new_branch`](#method.new_branch)
    /// can then fall back to the unsplit writer without the failed attempt
    /// having double-registered the records (`RootFileStreamerInfoContext::
    /// push` does not dedup; the file-level `add_streamer_info` deduplicates
    /// by name only at tree close).
    pub(crate) fn register_split_streamers(&mut self, streamers: Vec<StreamerInfo>) {
        for si in streamers {
            self.add_streamer(si);
        }
    }

    /// Add a new branch to the tree.
    ///
    /// Accepts any [`IntoIterator`] (collections such as `Vec<T>`, arrays `[T; N]`,
    /// ranges `0..10`, or iterators borrowing local data). At this point, the
    /// iterator is not consumed; it is pulled lazily when calling [`WriterTree::write`].
    /// The `T` type must implement [Marshaler](crate::Marshaler).
    ///
    /// A splittable `#[derive(Marshaler)]` custom struct is written as a
    /// split columnar `TBranchElement` hierarchy at [`DEFAULT_SPLIT_LEVEL`]
    /// (`99`, ROOT `Unroll` convention), exactly like
    /// [`new_branch_with_split`](#method.new_branch_with_split) with that
    /// level. Every other provider type — a primitive scalar, `String`,
    /// `Vec<T>`, `[T; N]` — and any custom struct carrying a field ROOT's
    /// split writer cannot represent (for instance a `Vec<Inner>` whose
    /// element struct has a non-splittable field, such as a nested struct)
    /// transparently falls back to the unsplit writer (`split_level = 0`),
    /// so this method never panics and never returns an error. Pass
    /// [`new_branch_with_split`](#method.new_branch_with_split) with
    /// `split_level <= 0` to force the unsplit layout for a splittable
    /// struct, or [`new_branch_with_basket_size`](#method.new_branch_with_basket_size)
    /// (always unsplit).
    ///
    /// In order to write a custom struct across multiple branches, derive
    /// [`WriteToTree`](crate::WriteToTree).
    pub fn new_branch<T, S>(&mut self, name: S, provider: impl IntoIterator<Item = T, IntoIter: 'a>)
    where
        T: Marshaler + 'a,
        S: AsRef<str>,
    {
        let provider = provider.into_iter();
        // Lot 7c-3: a splittable custom struct is written as a split
        // columnar hierarchy at `DEFAULT_SPLIT_LEVEL`; every other provider
        // type (`prepare_split_branch` rejects anything that is not a
        // splittable struct) and every struct carrying a field ROOT's split
        // writer cannot represent transparently falls back to the unsplit
        // writer, so this method never panics and never errors. The iterator
        // is consumed in exactly ONE of the two branches (the failed split
        // build never touches it, and the buffered streamer infos of a
        // failed attempt are dropped, never registered — the unsplit writer
        // registers its own).
        if let Ok(mut prepared) =
            WSplitBranch::prepare_split_branch::<T>(name.as_ref(), self, DEFAULT_SPLIT_LEVEL)
        {
            // The buffered streamer infos are registered on the tree BEFORE
            // the iterator is consumed: `take_streamers` drains them out of
            // the prepared branch while `from_prepared` still holds it by
            // value (the iterator itself moves in exactly this one branch).
            let mut streamers = prepared.take_streamers();
            self.register_split_streamers(std::mem::take(&mut streamers));
            let wsplit = WSplitBranch::from_prepared(prepared, provider);
            self.tree
                .branches
                .push(WBranchOrSplit::Split(Box::new(wsplit)));
            return;
        }
        let wbranchwb = WBranch::new::<T>(name.as_ref(), provider, self);
        self.tree
            .branches
            .push(WBranchOrSplit::Unsplit(Box::new(wbranchwb)));
    }

    /// Add a new branch to the tree, writing a custom struct as a split
    /// columnar `TBranchElement` hierarchy (Lot 7a/7c split writing).
    ///
    /// This is the explicit counterpart of [`new_branch`](#method.new_branch),
    /// which applies the same split layout by default at
    /// [`DEFAULT_SPLIT_LEVEL`] (`99`) for a splittable struct; use
    /// `split_level <= 0` here to force the unsplit layout (`split_level = 0`,
    /// the same one [`new_branch`](#method.new_branch) falls back to for a
    /// type ROOT's split writer cannot represent) while keeping the
    /// explicit split-branch API.
    ///
    /// `T` must be a `#[derive(Marshaler)]` custom struct: every field is a
    /// primitive scalar (`i8..u64`, `f32`, `f64`, `bool`), a 1D fixed-size
    /// array `[T; N]` of primitives, a `std::string` ([`String`]) or a 1D
    /// `std::vector` ([`Vec<T>`]) of primitives or `std::string` (Lot 7b);
    /// a nested custom struct field (any depth, e.g. `Outer -> Mid -> Inner`)
    /// or a `[Inner; N]` fixed array of a nested struct is also supported
    /// (Lot 7c-1), as is a `std::vector<Inner>` of nested structs (Lot 7c-2:
    /// split at `split_level >= 2` into a `kSTLNode` count branch plus one
    /// `kSTLMemberNode` column per splittable element field, at any nesting
    /// depth). A non-struct type or an element field that cannot split
    /// (a nested struct, `[Sub; N]` or `Vec<T>` inside `Inner`) returns
    /// `Err(crate::Error::Format(_))` instead of panicking or silently
    /// downgrading.
    ///
    /// The emitted file matches ROOT's own split writing exactly (verified
    /// against the ROOT 6.40.06 probe of a split struct and the ROOT-written
    /// reference `rootwrite.root`): a parent `TBranchElement` (`fID = -2`,
    /// `fType = 0`, `fStreamerType = -1`, `fSplitLevel = splitlevel`,
    /// `fEntryOffsetLen = 1000`, `fWriteBasket = 0`, one placeholder parent
    /// leaf) holding one child `TBranchElement` + `TLeafElement` per field
    /// (`fID = field index`, `fStreamerType` = `TStreamerElement::GetType()`,
    /// independent baskets). A `std::string` or `std::vector` child carries
    /// the `TStreamerSTL` / `TStreamerSTLstring` framing (`fStreamerType =
    /// 300` (`kSTL`), `fEntryOffsetLen = 1000`, child leaf `fLenType = 0` /
    /// `fType = 300`) and is read back by ROOT through `SetBranchAddress`
    /// (whole struct) or the `TTreeReader` / `TTreeReaderArray` columnar API.
    ///
    /// A `std::vector<Inner>` of nested structs splits at `split_level >= 2`
    /// into a `kSTLNode` count branch (`fType = 4`, single count leaf
    /// `"{name}_"`) plus one `kSTLMemberNode` column (`fType = 41`) per
    /// splittable element field (primitive scalar, `[T; N]` or `String`; an
    /// element field that cannot split makes the whole write return
    /// `Err(crate::Error::Format(_))`). Every split branch and leaf carries
    /// the element struct's ROOT `fMaximum` (the maximum vector length seen
    /// across the entries), so `TBranchElement::GetMaximum()` and
    /// `TLeafElement::GetMaximum()` both report it. At `split_level = 1` the
    /// `Vec<Inner>` field stays a single unsplit leaf (one class-buffer frame
    /// per entry).
    ///
    /// A nested custom struct field (`parent_level > 1`) splits into a
    /// `kObjectNode` sub-branch (`fType = 2`, `fStreamerType = 62` (`kAny`),
    /// `fSplitLevel = parent_level - 1`, `fEntryOffsetLen = 1000`, no leaf of
    /// its own) carrying the PARENT struct's class name/checksum (ROOT
    /// `Unroll` elides the nested class); inside the node EVERY field is a
    /// leaf child with `fSplitLevel = 0` and deeper nested structs are
    /// ELIDED into the same children (dot-joined names `mid.inner.det`, the
    /// nested class's own `TStreamerInfo` checksum, the node's own element
    /// class as `fParentName`). At `split_level = 1` a nested struct field
    /// stays a single unsplit leaf carrying the whole struct as one
    /// class-buffer frame per entry. `[Inner; N]` is ALWAYS a single unsplit
    /// leaf (`fStreamerType = 82`, leaf `fLen = N`), never split (ROOT
    /// `CannotSplit`). The child branch names follow ROOT's `Unroll`
    /// convention: bare field names (`"evt"` -> `"id"`, `"pos[3]"`) for a
    /// parent without a trailing dot, `evt_dot.id` for a parent named
    /// `"evt_dot."`.
    ///
    /// # Examples
    ///
    /// ```
    /// use oxyroot::{Marshaler, RootFile, WriterTree};
    ///
    /// #[derive(Marshaler)]
    /// struct Pt {
    ///     x: i32,
    ///     y: f32,
    /// }
    ///
    /// let path = std::env::temp_dir().join("oxyroot_split_example.root");
    /// {
    ///     let mut file = RootFile::create(&path).expect("create");
    ///     let mut tree = WriterTree::new("t");
    ///     let pts = vec![Pt { x: 1, y: 2.5 }, Pt { x: 3, y: 4.5 }];
    ///     // any `IntoIterator` works: an owned `Vec`, an iterator
    ///     // (`pts.iter().map(Clone::clone)`), a range, ...
    ///     tree.new_branch_with_split("evt", pts, 1)
    ///         .expect("split branch");
    ///     tree.write(&mut file).expect("write");
    ///     file.finish().expect("finish");
    /// }
    /// let _ = std::fs::remove_file(&path);
    /// ```
    pub fn new_branch_with_split<T, S>(
        &mut self,
        name: S,
        provider: impl IntoIterator<Item = T, IntoIter: 'a>,
        split_level: i32,
    ) -> crate::Result<()>
    where
        T: Marshaler + 'a,
        S: AsRef<str>,
    {
        if split_level <= 0 {
            // `split_level <= 0` explicitly opts out of split writing and
            // delegates to the unsplit branch behaviour (`split_level = 0`),
            // the same layout [`new_branch`](#method.new_branch) falls back
            // to for a type ROOT's split writer cannot represent.
            let wbranchwb = WBranch::new::<T>(name.as_ref(), provider.into_iter(), self);
            self.tree
                .branches
                .push(WBranchOrSplit::Unsplit(Box::new(wbranchwb)));
            return Ok(());
        }
        let wsplit =
            WSplitBranch::new::<T>(name.as_ref(), provider.into_iter(), self, split_level)?;
        // The split parent is a top-level tree entry; its live child branches
        // stay inside the `WSplitBranch` writer (their leaves are collected
        // in the tree's `fLeaves` array through
        // `WBranchOrSplit::collect_split_child_leaves`, matching the
        // `RefKey::Ptr` addresses used when marshalling each child
        // `TBranchElement`).
        self.tree
            .branches
            .push(WBranchOrSplit::Split(Box::new(wsplit)));
        Ok(())
    }

    /// Return the default basket size (in bytes) used for newly created branches.
    ///
    /// See [`with_basket_size`](#method.with_basket_size) and
    /// [`set_basket_size`](#method.set_basket_size) to change it. The default
    /// is `DEFAULT_BASKET_SIZE` (`256 * 1024` bytes), larger than ROOT's
    /// 32 KiB default to reduce per-basket overhead and improve compression
    /// throughput while keeping multi-threaded reads well-balanced.
    pub fn basket_size(&self) -> i32 {
        self.basket_size
    }

    /// Set the default basket size (in bytes) for subsequent branches (builder style).
    ///
    /// Values smaller than ROOT 6.32.24's minimum basket size (100 bytes, see
    /// `TBranch.cxx`) are clamped up to that minimum. Branches created before
    /// this call keep their previously assigned basket size.
    pub fn with_basket_size(mut self, basket_size: i32) -> Self {
        self.set_basket_size(basket_size);
        self
    }

    /// Set the default basket size (in bytes) for subsequent branches.
    ///
    /// Values smaller than ROOT 6.32.24's minimum basket size (100 bytes, see
    /// `TBranch.cxx`) are clamped up to that minimum. Branches created before
    /// this call keep their previously assigned basket size.
    pub fn set_basket_size(&mut self, basket_size: i32) {
        self.basket_size = clamp_basket_size(basket_size);
    }

    /// Add a new branch to the tree with an explicit basket size (in bytes),
    /// overriding the tree's default basket size for this branch only.
    ///
    /// Values smaller than ROOT 6.32.24's minimum basket size (100 bytes, see
    /// `TBranch.cxx`) are clamped up to that minimum. Previously created
    /// branches keep their basket size. See also
    /// [`new_branch`](#method.new_branch) for the tree-default variant.
    ///
    /// A branch created through this method is ALWAYS unsplit
    /// (`split_level = 0`): a custom struct written through it carries one
    /// class-buffer frame per entry instead of a split columnar hierarchy.
    /// Use [`new_branch_with_split`](#method.new_branch_with_split) to write
    /// a splittable custom struct as a split columnar hierarchy (or
    /// [`new_branch`](#method.new_branch), which applies that split layout
    /// by default at [`DEFAULT_SPLIT_LEVEL`]).
    pub fn new_branch_with_basket_size<T, S>(
        &mut self,
        name: S,
        provider: impl IntoIterator<Item = T, IntoIter: 'a>,
        basket_size: i32,
    ) where
        T: Marshaler + 'a,
        S: AsRef<str>,
    {
        let wbranchwb = WBranch::new_with_basket_size::<T>(
            name.as_ref(),
            provider.into_iter(),
            self,
            basket_size,
        );
        self.tree
            .branches
            .push(WBranchOrSplit::Unsplit(Box::new(wbranchwb)));
    }

    /// Effectively write the tree to the file.
    ///
    /// The branches are written until all provided iterator are exhausted. The branches are written all
    /// at the same time, the method jump from one iterator to another. During the writing, the callback
    /// registered with [add_callback](#method.add_callback) are called for each new entry:
    /// - Before writing branches with the argument [StateCallBack::Before](enum.StateCallBack.html)
    /// - Before writing each branch with the argument [StateCallBack::Branch](enum.StateCallBack.html)
    pub fn write(&mut self, file: &mut RootFile) -> crate::Result<()> {
        self.write_in_dir(file, &[], None)
    }

    /// Write this tree inside the given [`Directory`](crate::Directory) under
    /// its own tree name.
    pub fn write_in(&mut self, dir: &mut crate::Directory<'_>) -> crate::Result<()> {
        dir.write_tree(self)
    }

    /// Write this tree at a hierarchical path (e.g. `"a/b/mytree"`),
    /// creating any missing parent directories and using the final path
    /// segment as the tree's key name.
    pub fn write_at(&mut self, file: &mut RootFile, path: &str) -> crate::Result<()> {
        let (dir_segments, leaf_name) = crate::riofs::file::split_object_path(path)?;
        self.write_in_dir(file, &dir_segments, Some(leaf_name))
    }

    pub(crate) fn write_in_dir(
        &mut self,
        file: &mut RootFile,
        dir_path: &[String],
        name_override: Option<&str>,
    ) -> crate::Result<()> {
        if let Some(new_name) = name_override {
            self.tree.named.name = new_name.to_string();
        }
        let seek_pdir = file.ensure_dir_path(dir_path)?;

        let mut branchs_done = self
            .tree
            .branches
            .iter()
            .map(|_b| false)
            .collect::<Vec<_>>();
        let mut branches = std::mem::take(&mut self.tree.branches);
        let mut row_entries = 0i64;
        if !self.row_writers.is_empty() {
            let tree_name = self.tree.named.name().to_string();
            let mut row_writers = std::mem::take(&mut self.row_writers);
            let mut tot_bytes = 0i64;
            for rw in row_writers.iter_mut() {
                let mut ctx = RowWriteCtx {
                    tree_name: &tree_name,
                    branches: &mut branches,
                    file,
                    seek_pdir,
                    tot_bytes: 0,
                    entries: 0,
                };
                rw(&mut ctx)?;
                tot_bytes += ctx.tot_bytes;
                row_entries = row_entries.max(ctx.entries);
            }
            self.tree.tot_bytes += tot_bytes;
            self.row_writers = row_writers;
        }
        for &idx in &self.row_branch_indices {
            if let Some(done) = branchs_done.get_mut(idx) {
                *done = true;
            }
        }
        let mut iter_entries = 0i64;
        if branchs_done.iter().all(|d| *d) {
            // All branches were populated by row writers (no pull iterators left).
        } else if self.callbacks.is_empty() {
            // Batched write path (no registered callback): every branch
            // fills up to `BATCH_ENTRIES` entries per round through
            // `WBranchOrSplit::write_batch` — ONE virtual dispatch per
            // basket instead of one per entry. The round-robin ordering
            // across branches (and therefore the basket interleaving in
            // the file) and the branch-termination semantics are
            // preserved exactly: each branch advances by the entries its
            // batch wrote, a branch is done when its batch wrote nothing.
            // The tree entry count is the TOTAL number of entries the
            // longest branch wrote, exactly like the per-entry loop's
            // `tree.entries += 1` per round (a non-done branch always
            // advances by at least one entry per round, so the round
            // count equals the longest branch's entry count). Each
            // branch's own total is accumulated across rounds (the
            // per-entry loop bumps the tree counter once per round, so
            // a branch that stays active for N rounds contributes N).
            let batch_entries = batch_entries_for_basket_size(self.basket_size);
            let mut branch_totals = vec![0i64; branches.len()];
            loop {
                let mut any_written = false;
                let mut tot = 0i32;
                for (i, (b, d)) in branches.iter_mut().zip(branchs_done.iter_mut()).enumerate() {
                    if *d {
                        continue;
                    }
                    let (written, nbytes) =
                        b.writer_mut()
                            .write_batch(self, file, seek_pdir, batch_entries)?;
                    if written == 0 {
                        *d = true;
                    } else {
                        any_written = true;
                        branch_totals[i] += written as i64;
                        tot += nbytes;
                    }
                }
                // ROOT `TTree::fTotBytes` bookkeeping of the per-entry loop
                // (`self.tree.tot_bytes += tot`), accumulated per round.
                self.tree.tot_bytes += tot as i64;
                if branchs_done.iter().all(|d| *d) {
                    break;
                }
                // Safety net: a batch that wrote nothing for EVERY
                // non-done branch would loop forever (the per-entry loop
                // could not). Unreachable while `write_batch` returns 0
                // only on exhaustion, but a broken iterator must error
                // instead of spinning.
                if !any_written {
                    return Err(crate::Error::Format(
                        "WriterTree::write_in_dir: batched write made no progress \
                         while branches were still active"
                            .to_string(),
                    ));
                }
            }
            iter_entries = branch_totals.iter().max().copied().unwrap_or(0);
        } else {
            // Per-entry round-robin path: callbacks are documented as
            // called once per entry (`StateCallBack::Before` / `Branch`),
            // so the original loop is kept verbatim whenever at least one
            // callback is registered — 100% callback fidelity.
            loop {
                let mut tot = 0;
                let zip = 0;
                for f in self.callbacks.iter_mut() {
                    f(StateCallBack::Before);
                }
                for (b, d) in branches.iter_mut().zip(branchs_done.iter_mut()) {
                    if *d {
                        continue;
                    }
                    // The callback branch name is only consumed by registered
                    // callbacks: build it (a per-entry heap allocation) ONLY when
                    // at least one callback is registered, so the hot write path
                    // performs zero string allocation per branch when there are
                    // none (the common case). When callbacks ARE registered the
                    // name and its per-callback clone are unchanged.
                    if !self.callbacks.is_empty() {
                        // Read the branch name up front: the mutable borrow below
                        // lives for the whole `write` call (the `writer_mut` borrow
                        // of `b` must be released before the next iteration).
                        let name = b.branch().name().to_string();
                        for f in self.callbacks.iter_mut() {
                            f(StateCallBack::Branch(name.clone()));
                        }
                    }
                    match b.writer_mut().write(self, file, seek_pdir)? {
                        None => *d = true,
                        Some(nbytes) => {
                            tot += nbytes;
                        }
                    }
                }

                self.tree.tot_bytes += tot as i64;
                self.tree.zip_bytes += zip as i64;
                if branchs_done.iter().all(|d| *d) {
                    break;
                }
                iter_entries += 1;
            }
        }
        self.tree.entries += row_entries.max(iter_entries);
        self.tree.branches = branches;

        trace!(";WriterTree.write_all.entries:{:?}", self.tree.entries);

        self.close_in_dir(file, dir_path)?;
        Ok(())
    }

    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        trace!(";WriterTree.flush:{:?}", true);
        for b in self.tree.branches.iter_mut() {
            b.flush(file)?;
        }
        // Lot 7a split writing: refresh the parent `fBranches` attachment with
        // the final child branch state (entries, basket bookkeeping and
        // basket byte counts were accumulated in the live children after the
        // construction-time attachment in `WSplitBranch::new`).
        for b in self.tree.branches.iter_mut() {
            if let WBranchOrSplit::Split(ws) = b {
                ws.attach_children();
            }
        }
        Ok(())
    }

    /// Called by file close method.
    fn close_in_dir(
        &mut self,
        file: &mut RootFile,
        dir_path: &[String],
    ) -> crate::riofs::Result<()> {
        trace!(";WriterTree.close:{:?}", true);
        self.flush(file)?;

        let name = self.tree.named.name().to_string();
        file.put_object_in_dir(dir_path, &name, self)?;

        // `sinfos` is `None` when no streamer context was ever created
        // (default `Tree`): nothing to register in that case.
        if let Some(sis) = self.tree.sinfos.take() {
            for si in sis.list().iter() {
                file.add_streamer_info(si.clone());
            }
        }

        Ok(())
    }
}
