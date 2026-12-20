use crate::rbytes::wbuffer::RefKey;
use crate::rbytes::{RVersioner, WBuffer};
use crate::rcont::objarray::WriterObjArray;
use crate::rdict::StreamerInfo;
use crate::riofs::file::RootFileStreamerInfoContext;
#[cfg(test)]
use crate::rtree::branch::MIN_BASKET_SIZE;
use crate::rtree::branch::wbranch::{WBranch, WBranchOrSplit, WSplitBranch};
use crate::rtree::branch::{DEFAULT_BASKET_SIZE, clamp_basket_size};
use crate::rtree::tree::base::Tree;
use crate::rtree::tree::tio_features::TioFeatures;
use crate::{Marshaler, Named, Object, RootFile, rbase, rvers};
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

pub struct WriterTree<'a> {
    tree: Tree<WBranchOrSplit<'a>>,
    callbacks: Vec<Box<dyn FnMut(StateCallBack) + 'a>>,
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

    pub(crate) fn add_streamer(&mut self, si: StreamerInfo) {
        let sis = self.tree.sinfos.as_mut().unwrap();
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
    /// is `DEFAULT_BASKET_SIZE` (`32 * 1024` bytes), the same value ROOT's
    /// `TBranch` constructors use.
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
        loop {
            let mut tot = 0;
            let zip = 0;
            for f in self.callbacks.iter_mut() {
                f(StateCallBack::Before);
            }
            for (b, d) in branches.iter_mut().zip(branchs_done.iter_mut()) {
                // Read the branch name up front: the mutable borrow below
                // lives for the whole `write` call (the `writer_mut` borrow
                // of `b` must be released before the next iteration).
                let name = b.branch().name().to_string();
                for f in self.callbacks.iter_mut() {
                    f(StateCallBack::Branch(name.clone()));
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
            self.tree.entries += 1;
        }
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

        let sis = self.tree.sinfos.take().unwrap();

        for si in sis.list().iter() {
            file.add_streamer_info(si.clone());
        }

        Ok(())
    }
}

impl Marshaler for WriterTree<'_> {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len();
        let beg = w.pos();
        trace!(
            ";WriterTree.marshal.a{beg}.auto_flush:{:?}",
            self.tree.auto_flush
        );
        let hdr = w.write_header(self.class(), Self::rversion(self))?;

        trace!(";WriterTree.marshal.a{beg}.pos.before.named:{:?}", w.pos());
        w.write_object(&self.tree.named)?;
        trace!(
            ";WriterTree.marshal.a{beg}.pos.before.attline:{:?}",
            w.pos()
        );

        w.write_object(&self.tree.attline)?;
        trace!(
            ";WriterTree.marshal.a{beg}.pos.before.attfill:{:?}",
            w.pos()
        );

        // trace!(";WriterTree.marshal.buf.value:{:?}", w.p());
        w.write_object(&self.tree.attfill)?;
        trace!(
            ";WriterTree.marshal.a{beg}.pos.before.attmarker:{:?}",
            w.pos()
        );
        // trace!(";WriterTree.marshal.buf.value:{:?}", w.p());
        w.write_object(&self.tree.attmarker)?;

        w.write_i64(self.tree.entries)?;
        w.write_i64(self.tree.tot_bytes)?;
        w.write_i64(self.tree.zip_bytes)?;
        w.write_i64(self.tree.saved_bytes)?;
        w.write_i64(self.tree.flushed_bytes)?;
        w.write_f64(self.tree.weight)?;
        w.write_i32(self.tree.timer_interval)?;
        w.write_i32(self.tree.scan_field)?;
        w.write_i32(self.tree.update)?;
        w.write_i32(self.tree.default_entry_offset_len)?;

        w.write_i32(self.tree.clusters.ranges.len().try_into()?)?;

        w.write_i64(self.tree.max_entries)?;
        w.write_i64(self.tree.max_entry_loop)?;
        w.write_i64(self.tree.max_virtual_size)?;
        // trace!(";WriterTree.marshal.buf.value:{:?}", w.p());
        w.write_i64(self.tree.auto_save)?;
        // trace!(";WriterTree.marshal.buf.value:{:?}", w.p());
        trace!(";WriterTree.marshal.auto_flush:{:?}", self.tree.auto_flush);
        trace!(";WriterTree.marshal.auto_save:{:?}", self.tree.auto_save);
        trace!(";WriterTree.marshal.estimate:{:?}", self.tree.estimate);
        w.write_i64(self.tree.auto_flush)?;
        w.write_i64(self.tree.estimate)?;

        w.write_i8(0)?;
        w.write_array_i64(&self.tree.clusters.ranges)?;
        w.write_i8(0)?;
        w.write_array_i64(&self.tree.clusters.sizes)?;
        w.write_object(&self.tree.iobits)?;
        trace!(";WriterTree.marshal.buf.value:{:?}", w.p());

        {
            // The `fBranches` array is a `TObjArray` of the branch objects
            // themselves (`TBranch` / `TBranchElement`), each keyed by its
            // memory address so the `refs_p` reference table deduplicates
            // them (ROOT writes `TBranch` / `TBranchElement`, not the writer
            // wrapper enum).
            let mut branches = WriterObjArray::new();
            // let tbranches = std::mem::take()
            for b in self.tree.branches.iter() {
                let branch = b.branch();
                match branch {
                    crate::Branch::Base(tb) => {
                        branches.push(tb, RefKey::Ptr(std::ptr::from_ref(tb) as usize));
                    }
                    crate::Branch::Element(te) => {
                        branches.push(te, RefKey::Ptr(std::ptr::from_ref(te) as usize));
                    }
                }
            }
            w.write_object(&branches)?;
        }

        trace!(";WriterTree.marshal.buf.value:{:?}", &w.p()[len..]);
        {
            let mut leaves = WriterObjArray::new();
            for b in self.tree.branches.iter() {
                // Lot 7a/7c-1 split writing: a split parent branch's leaves
                // (its placeholder) AND every child leaf of the hierarchy are
                // part of the tree's `fLeaves` array (ROOT `TTree::
                // GetListOfLeaves` collects every leaf of the branch
                // hierarchy; probe: 10 unique leaves for the nested struct
                // tree). `collect_split_child_leaves` walks the whole
                // hierarchy (placeholder included) and returns the leaves with
                // the SAME reference key the branches serialize them under, so
                // the `refs_p` reference table deduplicates them: the
                // `RefKey::Ptr` heap address of the leaf for every leaf in
                // the hierarchy — including the `kSTLNode` count leaf of a
                // split `Vec<Inner>` hierarchy (Lot 7c-2): the count leaf is
                // serialized INLINE in its branch's own `fLeaves`, so it
                // carries the same `RefKey::Ptr` address key as any other
                // leaf. An unsplit branch contributes its own leaves here.
                if matches!(b, WBranchOrSplit::Split(_)) {
                    for (leaf, key) in b.collect_split_child_leaves() {
                        leaves.push(leaf, key);
                    }
                } else {
                    for leaf in b.branch().tbranch().leaves.iter() {
                        leaves.push(leaf, RefKey::Ptr(std::ptr::from_ref(leaf) as usize));
                    }
                }
            }

            w.write_object(&leaves)?;
        }
        {
            w.write_object_nil()?;
            w.write_object_nil()?;
            w.write_object_nil()?;
            w.write_object_nil()?;
            w.write_object_nil()?;
            w.write_object_nil()?;
            w.write_object_nil()?;
        }

        let ret = w.set_header(hdr)?;
        trace!(";WriterTree.marshal.buf.value:{:?}", &w.p()[len..]);
        Ok(ret)

        // trace!(";WriterTree.marshal.buf.value:{:?}", w.p());
    }
}

impl Object for WriterTree<'_> {
    fn class(&self) -> &'_ str {
        "TTree"
    }
}

impl Named for WriterTree<'_> {
    fn name(&self) -> &'_ str {
        self.tree.named.name()
    }

    fn title(&self) -> &'_ str {
        self.tree.named.title()
    }
}

impl RVersioner for WriterTree<'_> {
    fn rversion(&self) -> i16 {
        rvers::TREE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh `WriterTree` defaults to `DEFAULT_BASKET_SIZE`,
    /// `with_basket_size` / `set_basket_size` update the default with
    /// clamping, and `new_branch` vs `new_branch_with_basket_size` assign the
    /// expected `basket_size` to each branch without mutating previously
    /// created branches.
    #[test]
    fn writer_tree_basket_size_default_clamp_and_propagation() {
        // default
        let tree = WriterTree::new("t");
        assert_eq!(tree.basket_size(), DEFAULT_BASKET_SIZE);

        // builder style with clamping
        let tree = WriterTree::new("t").with_basket_size(256);
        assert_eq!(tree.basket_size(), 256);
        let tree = tree.with_basket_size(-5);
        assert_eq!(tree.basket_size(), MIN_BASKET_SIZE);

        // mutable setter with clamping
        let mut tree = WriterTree::new("t");
        tree.set_basket_size(512);
        assert_eq!(tree.basket_size(), 512);
        tree.set_basket_size(0);
        assert_eq!(tree.basket_size(), MIN_BASKET_SIZE);
        tree.set_basket_size(1024);

        // propagation to branches: default vs per-branch override, and no
        // mutation of previously created branches
        let mut tree = WriterTree::new("t"); // default 32 * 1024
        tree.new_branch("v_default", 0..10i32);
        tree.set_basket_size(256);
        tree.new_branch("v_after_set", 0..10i32);
        tree.new_branch_with_basket_size("v_override", 0..10i32, 512);
        tree.new_branch_with_basket_size("v_clamped", 0..10i32, -1);

        let sizes: Vec<i32> = tree
            .tree
            .branches
            .iter()
            .map(|b| b.branch().tbranch().basket_size)
            .collect();
        assert_eq!(
            sizes,
            vec![DEFAULT_BASKET_SIZE, 256, 512, MIN_BASKET_SIZE],
            "each branch must carry the basket size in effect when it was created"
        );
        // the tree default itself is untouched by per-branch overrides
        assert_eq!(tree.basket_size(), 256);
    }

    #[test]
    fn writer_tree_borrows_non_static_iterators_and_callbacks() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_non_static_writer_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        let xs = vec![10_i32, 20, 30];
        let mut callback_count = 0_usize;

        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("borrowed");
            tree.new_branch("x", xs.iter().copied());
            tree.new_branch("half", xs.iter().map(|&v| v as f64 * 0.5));
            tree.add_callback(Box::new(|_| {
                callback_count += 1;
            }));
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish file");
        }

        assert!(callback_count > 0);
        // `xs` remained borrowed cleanly and is still owned/usable afterwards.
        assert_eq!(xs, vec![10, 20, 30]);

        {
            let mut file = RootFile::open(&path).expect("reopen temp RootFile");
            let tree = file.get_tree("borrowed").expect("get tree");
            let got_x: Vec<i32> = tree
                .branch("x")
                .unwrap()
                .as_iter::<i32>()
                .unwrap()
                .collect();
            let got_half: Vec<f64> = tree
                .branch("half")
                .unwrap()
                .as_iter::<f64>()
                .unwrap()
                .collect();
            assert_eq!(got_x, vec![10, 20, 30]);
            assert_eq!(got_half, vec![5.0, 10.0, 15.0]);
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writer_tree_accepts_into_iterator_collections() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_into_iter_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        let vec_vals = vec![1_i32, 2, 3];
        let arr_vals = [10.0_f64, 20.0, 30.0];

        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("cols");
            tree.new_branch("v", vec_vals);
            tree.new_branch_with_basket_size("a", arr_vals, 256);
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish file");
        }

        {
            let mut file = RootFile::open(&path).expect("reopen temp RootFile");
            let tree = file.get_tree("cols").expect("get tree");
            let got_v: Vec<i32> = tree
                .branch("v")
                .unwrap()
                .as_iter::<i32>()
                .unwrap()
                .collect();
            let got_a: Vec<f64> = tree
                .branch("a")
                .unwrap()
                .as_iter::<f64>()
                .unwrap()
                .collect();
            assert_eq!(got_v, vec![1, 2, 3]);
            assert_eq!(got_a, vec![10.0, 20.0, 30.0]);
        }

        let _ = std::fs::remove_file(&path);
    }

    // -----------------------------------------------------------------------
    // Lot 7a: split (columnar) writing of flat custom structs
    // -----------------------------------------------------------------------

    #[cfg(feature = "derive")]
    use crate::Marshaler;
    #[cfg(feature = "derive")]
    use crate::rtree::leaf::Leaf;
    use crate::{RootFile, WriterTree};

    // The derive-generated `Marshaler` impl references `oxyroot::…` paths;
    // alias the crate to itself so the derive output resolves inside the
    // oxyroot crate itself.
    #[cfg(feature = "derive")]
    use crate as oxyroot;

    /// Flat custom struct mirroring the ROOT 6.40.06 probe `FlatEvt`: one
    /// scalar of every primitive width plus two fixed arrays (a `float[3]`
    /// and an unsigned `ushort[2]`), the shape the split writer must support.
    #[cfg(feature = "derive")]
    #[derive(Marshaler)]
    #[oxyroot(class_name = "FlatEvt")]
    struct FlatEvt {
        id: i32,
        energy: f32,
        weight: f64,
        flag: bool,
        pos: [f32; 3],
        mask: [u16; 2],
    }

    #[cfg(feature = "derive")]
    fn flatevt_value(i: i32) -> FlatEvt {
        FlatEvt {
            id: i * 13 - 42,
            energy: i as f32 * 0.5,
            weight: i as f64 * 0.25,
            flag: i % 2 == 0,
            pos: [i as f32 + 0.5, 1.5, 2.5],
            mask: [i as u16, 7],
        }
    }

    /// Build a split branch of `FlatEvt` named `name` with `split_level` and
    /// write the tree (3 entries) to `path`; returns the tree for inspection.
    #[cfg(feature = "derive")]
    fn write_split_tree(path: &std::path::Path, name: &str, split_level: i32) {
        let mut file = RootFile::create(path).expect("create");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split(name, (0..3i32).map(flatevt_value), split_level)
            .expect("split branch");
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
    }

    /// The parent `TBranchElement` must carry the probe metadata: `fID = -2`,
    /// `fType = 0`, `fStreamerType = -1`, `fSplitLevel = split_level`,
    /// `fEntryOffsetLen = 1000`, `fWriteBasket = 0`, one placeholder parent
    /// leaf (`fLen = 1`, `fLenType = 0`, `fID = -2`, `fLeafType = -1`) and the
    /// struct `TStreamerInfo` checksum / class version.
    #[test]
    #[cfg(feature = "derive")]
    fn split_parent_branch_carries_probe_metadata() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_split_parent_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        write_split_tree(&path, "evt", 1);

        let mut f = RootFile::open(&path).expect("open");
        let tree = f.get_tree("t").expect("get tree");
        let b = tree.branch("evt").expect("branch evt");
        let te = match b {
            crate::Branch::Element(te) => te,
            other => panic!("evt must be a TBranchElement, got {:?}", other.class()),
        };
        assert_eq!(te.element_id(), -2, "parent fID");
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
            "parent fType = 0 (kLeafNode)"
        );
        assert_eq!(te.streamer_type(), -1, "parent fStreamerType");
        let tb = &te.branch;
        assert_eq!(tb.split_level, 1, "parent fSplitLevel");
        assert_eq!(tb.entry_offset_len, 1000, "parent fEntryOffsetLen");
        assert_eq!(tb.write_basket, 0, "parent fWriteBasket");
        assert_eq!(tb.basket_entry, vec![0], "parent fBasketEntry");
        assert_eq!(tb.branches.len(), 6, "parent fBranches = 6 children");
        assert_eq!(tb.leaves.len(), 1, "parent has one placeholder leaf");
        let leaf = &tb.leaves[0];
        assert_eq!(leaf.name(), "evt", "placeholder leaf name");
        assert_eq!(leaf.etype(), 0, "placeholder leaf etype (TLeaf lenType)");
        assert_eq!(leaf.len(), 1, "placeholder leaf fLen = 1 (TLeaf len field)");
        // Probe: the placeholder parent leaf carries `fLenType = 0`,
        // `fID = -2`, `fLeafType = -1`.
        if let Leaf::Element(le) = leaf {
            assert_eq!(le.ltype, -1, "placeholder leaf fLeafType = -1");
            assert_eq!(le.id(), -2, "placeholder leaf fID = -2");
        } else {
            panic!("placeholder leaf must be a TLeafElement");
        }
        // The streamer info checksum of `FlatEvt` must be carried by the
        // parent (computed, never hardcoded).
        let all = crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<FlatEvt>()
            .expect("FlatEvt streamer infos");
        let si = &all[0];
        assert_eq!(si.name(), "FlatEvt");
        let expected_chksum = si.chksum();
        assert_eq!(te.chksum(), expected_chksum as i32, "parent chksum");
        assert_eq!(te.clsver(), si.clsver() as i16, "parent clsver");

        drop(tree);
        drop(f);
        let _ = std::fs::remove_file(&path);
    }

    /// Every child branch must carry the probe metadata (bare-name
    /// convention): name, title, `fID = field index`, `fType = 0`,
    /// `fStreamerType = TStreamerElement::GetType()`, `fParentName =
    /// "FlatEvt"`, `fSplitLevel = 0`, one `TLeafElement` with the right
    /// name/title/len/lentype/id/unsigned flag, and the struct checksum.
    #[test]
    #[cfg(feature = "derive")]
    fn split_child_branches_carry_probe_metadata() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_split_children_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        write_split_tree(&path, "evt", 1);

        let mut f = RootFile::open(&path).expect("open");
        let tree = f.get_tree("t").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");
        let children = parent.branches().collect::<Vec<_>>();
        assert_eq!(children.len(), 6, "six field children");

        // (name, streamer type code, leaf len, leaf fLenType element size,
        // unsigned) from the ROOT 6.40.06 probe (`/tmp/lot7a_probe/probe_out.txt`).
        // ROOT writes the branch `fStreamerType` into the child leaf's `fType`
        // (`tree/tree/src/TBranchElement.cxx`:
        // `new TLeafElement(this, name, fID, fStreamerType)`), so the leaf
        // `fType` equals the streamer type code column below.
        let expected: [(&str, i32, i32, i32, bool); 6] = [
            ("id", 3, 1, 4, false),
            ("energy", 5, 1, 4, false),
            ("weight", 8, 1, 8, false),
            ("flag", 18, 1, 1, false),
            ("pos[3]", 25, 3, 4, false),
            ("mask[2]", 32, 2, 2, true),
        ];
        for (child, (name, stype, len, lentype, unsigned)) in children.iter().zip(expected.iter()) {
            let te = match child {
                crate::Branch::Element(te) => te,
                other => panic!("child {} must be a TBranchElement", other.name()),
            };
            assert_eq!(te.name(), *name, "child name");
            assert_eq!(te.branch.named.title(), *name, "child title");
            assert_eq!(
                te.element_id(),
                expected.iter().position(|e| e.0 == *name).unwrap() as i32,
                "child fID"
            );
            assert_eq!(
                te.branch_element_type(),
                crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
                "child {} fType = 0",
                name
            );
            assert_eq!(te.streamer_type(), *stype, "child {} fStreamerType", name);
            assert_eq!(te.parent_name(), "FlatEvt", "child {} fParentName", name);
            assert_eq!(te.branch.split_level, 0, "child {} fSplitLevel", name);
            // ROOT carries the struct's TStreamerInfo checksum / class version
            // on every branch of the split hierarchy (probe); compute it from
            // the same streamer the writer registered (never hardcoded).
            let si =
                crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<FlatEvt>()
                    .expect("FlatEvt streamer infos");
            assert_eq!(
                te.chksum(),
                si[0].chksum() as i32,
                "child {} chksum (probe)",
                name
            );
            assert_eq!(
                te.clsver(),
                si[0].clsver() as i16,
                "child {} clsver (probe)",
                name
            );
            assert_eq!(te.branch.leaves.len(), 1, "child {} has one leaf", name);
            let leaf = &te.branch.leaves[0];
            let expected_leaf_name = match name.rfind('[') {
                Some(pos) => &name[..pos],
                None => *name,
            };
            assert_eq!(leaf.name(), expected_leaf_name, "child {} leaf name", name);
            assert_eq!(leaf.title(), *name, "child {} leaf title", name);
            assert_eq!(leaf.len(), *len, "child {} leaf len", name);
            assert_eq!(
                leaf.etype(),
                *lentype,
                "child {} leaf fLenType (element size)",
                name
            );
            // `Leaf::unsigned` returns `None` for `TLeafElement` leaves; the
            // probe's unsigned flag lives in the on-file `TLeaf::fIsUnsigned`.
            assert_eq!(
                leaf.tleaf().is_unsigned(),
                *unsigned,
                "child {} leaf unsigned",
                name
            );
            if let Leaf::Element(le) = leaf {
                let idx = expected.iter().position(|e| e.0 == *name).unwrap() as i32;
                assert_eq!(le.id(), idx, "child {} leaf fID", name);
                // ROOT writes the branch `fStreamerType` as the leaf `fType`.
                assert_eq!(le.ltype(), *stype, "child {} leaf fType", name);
            }
        }

        drop(tree);
        drop(f);
        let _ = std::fs::remove_file(&path);
    }

    // -----------------------------------------------------------------------
    // Lot 7c-3: `new_branch` defaults to split-99 for splittable structs,
    // transparent unsplit fallback otherwise (no panic, no duplicate
    // streamers)
    // -----------------------------------------------------------------------

    /// The element struct of an UNSPLITTABLE `Vec<Inner>`: its `Vec<String>`
    /// field makes `validate_stl_element_fields` reject the split `Vec<Inner>`
    /// hierarchy, so a struct carrying it as a field cannot split and must
    /// fall back to the unsplit writer through `new_branch`.
    #[cfg(feature = "derive")]
    #[derive(Marshaler)]
    #[oxyroot(class_name = "VecEvt7c3Inner")]
    struct VecEvt7c3Inner {
        tags: Vec<String>,
    }

    /// Top struct carrying the unsplittable `Vec<Inner>` field: at
    /// `DEFAULT_SPLIT_LEVEL = 99` (remaining level `>= 2`) the field MUST
    /// split into a `kSTLNode` + `kSTLMemberNode` hierarchy, which
    /// `validate_stl_element_fields` rejects because the element struct
    /// carries a `Vec<String>` field.
    #[cfg(feature = "derive")]
    #[derive(Marshaler)]
    #[oxyroot(class_name = "VecEvt7c3")]
    struct VecEvt7c3 {
        hits: Vec<VecEvt7c3Inner>,
    }

    /// `new_branch` on a splittable custom struct must create a SPLIT branch
    /// at `DEFAULT_SPLIT_LEVEL` (`fSplitLevel = 99` on the parent).
    #[test]
    #[cfg(feature = "derive")]
    fn new_branch_splits_splittable_struct_at_default_level() {
        let mut tree = WriterTree::new("t");
        tree.new_branch("evt", (0..3i32).map(flatevt_value));
        match &tree.tree.branches[0] {
            WBranchOrSplit::Split(ws) => {
                assert_eq!(
                    ws.branch().tbranch().split_level,
                    DEFAULT_SPLIT_LEVEL,
                    "splittable struct must split at DEFAULT_SPLIT_LEVEL"
                );
                assert_eq!(
                    DEFAULT_SPLIT_LEVEL, 99,
                    "DEFAULT_SPLIT_LEVEL is the ROOT Unroll convention"
                );
            }
            other => panic!(
                "splittable struct must create a Split branch, got {:?}",
                other.branch().class()
            ),
        }
        drop(tree);
    }

    /// `new_branch` on an UNSPLITTABLE custom struct (a `Vec<Inner>` whose
    /// element struct carries a `String` field) must fall back to the unsplit
    /// writer WITHOUT panicking, and the failed split attempt must not leave
    /// duplicate streamer records on the tree.
    #[test]
    #[cfg(feature = "derive")]
    fn new_branch_falls_back_to_unsplit_for_unsplittable_struct() {
        let mut tree = WriterTree::new("t");
        // Must not panic: the split build fails (the element struct's `String`
        // field cannot split inside a `kSTLMemberNode` column) and the
        // unsplit writer takes over.
        tree.new_branch(
            "evt",
            (0..3i32).map(|i| VecEvt7c3 {
                hits: vec![VecEvt7c3Inner {
                    tags: vec![format!("tag{i}a"), format!("tag{i}b")],
                }],
            }),
        );
        match &tree.tree.branches[0] {
            WBranchOrSplit::Unsplit(_) => {}
            other => panic!(
                "unsplittable struct must fall back to Unsplit, got {:?}",
                other.branch().class()
            ),
        }
        // The failed split attempt must not have registered anything: the
        // unsplit writer registered exactly the struct's own streamer records
        // (`VecEvt7c3` + `VecEvt7c3Inner`), with no duplicate.
        let sinfos = tree.tree.sinfos.as_ref().expect("sinfos");
        let names: Vec<&str> = sinfos.list().iter().map(|si| si.name()).collect();
        assert_eq!(
            names,
            vec!["VecEvt7c3", "VecEvt7c3Inner"],
            "the failed split attempt must not leave duplicate streamer records"
        );
        drop(tree);
    }

    /// `new_branch` on a primitive provider must create an UNSPLIT branch
    /// (`split_level = 0`), never a split one.
    #[test]
    fn new_branch_keeps_primitives_unsplit() {
        let mut tree = WriterTree::new("t");
        tree.new_branch("v", 0..5i32);
        match &tree.tree.branches[0] {
            WBranchOrSplit::Unsplit(wb) => {
                assert_eq!(
                    wb.branch().tbranch().split_level,
                    0,
                    "a primitive branch must stay unsplit"
                );
            }
            other => panic!(
                "primitive provider must create an Unsplit branch, got {:?}",
                other.branch().class()
            ),
        }
        drop(tree);
    }

    /// `new_branch_with_split(.., 0)` on a splittable struct must keep the
    /// explicit unsplit opt-out: an `Unsplit` branch, not a split one.
    #[test]
    #[cfg(feature = "derive")]
    fn new_branch_with_split_zero_forces_unsplit() {
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", (0..3i32).map(flatevt_value), 0)
            .expect("split_level 0 must be accepted");
        match &tree.tree.branches[0] {
            WBranchOrSplit::Unsplit(_) => {}
            other => panic!(
                "split_level 0 must force Unsplit, got {:?}",
                other.branch().class()
            ),
        }
        drop(tree);
    }
}
