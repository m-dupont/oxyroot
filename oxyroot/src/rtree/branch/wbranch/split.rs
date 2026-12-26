// Split-parent writer types of `wbranch` (pure code motion).

use super::WBranch;
use super::split_prepare::{
    PreparedSplitBranch, SplitChild, collect_branch_leaves, split_child_branch, write_split_child,
};
use crate::rbytes::wbuffer::RefKey;
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::WriterTree;
use crate::{Branch, Marshaler, RootFile};
use std::fmt::Debug;

/// Placeholder item iterator of a split parent while its type-erased field
/// iterator is temporarily swapped out of [`WSplitBranch`] (see
/// [`WSplitBranch::write`]). Pulling it is a programming error, so it panics
/// instead of silently writing nothing.
struct NeverSplitFieldIter;

impl SplitFieldIter for NeverSplitFieldIter {
    #[cfg_attr(
        not(test),
        expect(
            clippy::panic,
            reason = "never-called placeholder iterator for split parent branch"
        )
    )]
    fn fill_next(
        &mut self,
        _split: &WSplitBranch<'_>,
        _file: &mut RootFile,
        _seek_pdir: i64,
        _children: &mut [SplitChild<'_>],
    ) -> crate::riofs::Result<Option<i32>> {
        panic!(
            "internal error: a split parent branch must be driven through \
             its type-erased field iterator, not the placeholder iterator"
        )
    }
}
// ---------------------------------------------------------------------------
// Lot 7a: split (columnar) writing of flat custom structs
// ---------------------------------------------------------------------------

/// A branch entry of [`WriterTree`]: either an unsplit [`WBranch`] or a split
/// columnar parent with one child branch per struct field (Lot 7a, see
/// [`WriterTree::new_branch_with_split`]).
pub(crate) enum WBranchOrSplit<'a> {
    /// Unsplit branch (the classic [`WBranch`] path, `split_level = 0`).
    /// Boxed to keep the enum size small (`clippy::large_enum_variant`).
    Unsplit(Box<WBranch<'a>>),
    /// Split parent branch (`fSplitLevel >= 1`): one `TBranchElement` parent
    /// holding one child `TBranchElement` + `TLeafElement` per struct field,
    /// each child with its own baskets. Boxed to keep the enum size close to
    /// the unsplit variant (`clippy::large_enum_variant`).
    Split(Box<WSplitBranch<'a>>),
}

impl<'a> WBranchOrSplit<'a> {
    pub(crate) fn branch(&self) -> &Branch {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.branch(),
            WBranchOrSplit::Split(ws) => ws.branch(),
        }
    }

    /// Borrow the writer side of the branch entry (unsplit [`WBranch`] or the
    /// split parent's children), used by the tree writer loop to pull entries.
    /// The returned borrow is typed `&mut WBranchOrSplit<'a>` (not an object
    /// reference) so the object lifetime and the `'a` item lifetime of the
    /// tree stay distinct.
    pub(crate) fn writer_mut(&mut self) -> &mut WBranchOrSplit<'a> {
        self
    }

    /// Collect the child leaves of a split parent branch with the `RefKey::Ptr`
    /// addresses used when serializing the child branches (Lot 7a split
    /// writing): the `TTree::fLeaves` array must carry every child leaf at the
    /// same address as the child branch's own `fLeaves` entry, so ROOT's
    /// reference table deduplicates them. Unsplit branches contribute nothing.
    pub(crate) fn collect_split_child_leaves(&self) -> Vec<(&Leaf, RefKey)> {
        match self {
            WBranchOrSplit::Unsplit(_) => Vec::new(),
            WBranchOrSplit::Split(ws) => ws.child_leaf_addresses(),
        }
    }

    /// Write one entry (pull the next item of every branch iterator into the
    /// current baskets); returns `Ok(None)` when every iterator is exhausted.
    pub(crate) fn write(
        &mut self,
        tree: &mut WriterTree<'a>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<Option<i32>> {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.write(tree, file, seek_pdir),
            WBranchOrSplit::Split(ws) => ws.write(tree, file, seek_pdir),
        }
    }

    /// Batched counterpart of [`write`](#method.write): pull up to
    /// `max_entries` consecutive entries of this branch into the current
    /// baskets, in ONE monomorphized loop for an unsplit branch
    /// ([`WBranch::write_batch`]) and one entry at a time for a split
    /// parent (its `SplitFieldIter` field-push machinery is untouched, so
    /// a split round writes exactly one entry — the batch cap keeps the
    /// round-robin interleaving of the tree writer loop unchanged).
    /// Returns `(entries_written, bytes_written)`: the number of entries
    /// written (`0` means the branch's iterator is exhausted) and the
    /// total bytes those entries contributed to the baskets (the tree
    /// writer's `tree.tot_bytes` accumulator, ROOT `TTree::fTotBytes`).
    pub(crate) fn write_batch(
        &mut self,
        tree: &mut WriterTree<'a>,
        file: &mut RootFile,
        seek_pdir: i64,
        max_entries: usize,
    ) -> crate::riofs::Result<(usize, i32)> {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.write_batch(tree, file, seek_pdir, max_entries),
            WBranchOrSplit::Split(_) => {
                // A split parent fills every child branch field by field
                // per entry; batching its items would require reworking
                // `SplitFieldIter`, so one entry per call (exactly the
                // per-entry `write` path).
                match self.write(tree, file, seek_pdir)? {
                    Some(bytes) => Ok((1, bytes)),
                    None => Ok((0, 0)),
                }
            }
        }
    }

    /// Push one already-available item directly into this branch (unsplit or
    /// split), bypassing pull iterators and callbacks.
    #[inline]
    pub(crate) fn push_item<U: Marshaler>(
        &mut self,
        item: &U,
        tree_name: &str,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.push_item(item, tree_name, file, seek_pdir),
            WBranchOrSplit::Split(ws) => ws.push_item(item, file, seek_pdir),
        }
    }

    /// Flush the current basket(s) at tree close.
    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.flush(file),
            WBranchOrSplit::Split(ws) => ws.flush_children(file),
        }
    }
}

/// Split (columnar) writer of a flat custom struct (Lot 7a): a parent
/// `TBranchElement` carrying one placeholder leaf plus one child
/// `TBranchElement` + `TLeafElement` per struct field, each child with its own
/// baskets.
///
/// The emitted hierarchy matches ROOT's own split writing exactly (verified
/// against the ROOT 6.40.06 probe of a split `FlatEvt` struct):
///
/// * parent `TBranchElement`: `fID = -2`, `fType = 0`, `fStreamerType = -1`,
///   `fSplitLevel = split_level`, `fEntryOffsetLen = 1000`, `fWriteBasket = 0`
///   (the parent never fills its own basket), `fBranches` = the child branches,
///   one placeholder parent leaf (`fLen = 1`, `fLenType = 0`, `fID = -2`,
///   `fLeafType = -1`), and the `TStreamerInfo` checksum/class version of the
///   struct class;
/// * each child `TBranchElement`: `fID = field index`, `fType = 0`,
///   `fStreamerType = TStreamerElement::GetType()` (the streamer element type
///   code, e.g. 3 `kInt`, 25 `kOffsetL + kFloat` for `float[N]`),
///   `fParentName = <struct class name>`, `fSplitLevel = 0`, its own baskets
///   and its own `TLeafElement` (`fID = field index`, `fLen` = field length,
///   `fLenType` = element type code, `fIsUnsigned` for unsigned types);
/// * child branch names follow ROOT's `Unroll` convention: bare field names
///   (`"evt"` -> `"id"`, `"pos[3]"`) when the parent name does not end with a
///   dot, `<parent>.<field>` when it does (`"evt_dot."` -> `"evt_dot.id"`);
///   the child leaf name/title likewise (`"pos"` / `"pos[3]"`).
pub(crate) struct WSplitBranch<'a> {
    /// Parent split branch (`Branch::Element`): carries the placeholder leaf,
    /// `fBranches` (the finalized child branches, attached at the first entry)
    /// and the struct class metadata.
    branch: Branch,
    /// The live child branches of the parent, in field order (Lot 7c-1: a
    /// nested-struct field splits into a `SplitChild::Group`
    /// `kObjectNode` with its own recursive children, every other field is a
    /// `SplitChild::Leaf` basket writer).
    children: Vec<SplitChild<'a>>,
    /// Type-erased per-entry iterator of the struct items: each entry is
    /// pulled once and pushed to every child branch in field order.
    iterator: Box<dyn SplitFieldIter + 'a>,
    /// ROOT class name of the split struct (child `fParentName`, and the
    /// `TStreamerInfo` the parent carries its checksum from).
    class_name: String,
    /// `fSplitLevel` of the parent branch.
    split_level: i32,
    /// Tree name baked into every child basket key.
    pub(super) tree_name: String,
    /// Directory seek position of the tree, baked into every child basket key.
    seek_pdir: i64,
}

impl Debug for WSplitBranch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WSplitBranch")
            .field("branch", &self.branch)
            .field("children", &self.children)
            .field("class_name", &self.class_name)
            .field("split_level", &self.split_level)
            .finish()
    }
}

impl<'a> WSplitBranch<'a> {
    pub(crate) fn branch(&self) -> &Branch {
        &self.branch
    }

    /// The live child branches of the parent, in field order.
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn children(&self) -> &[SplitChild<'_>] {
        &self.children
    }

    /// Mutable access to the split children (Lot 7c-2): used by the unit tests
    /// to drive the `max_len` bookkeeping and the `fMaximum` sync of a
    /// `SplitChild::StlVec` without writing an entry. The returned slice keeps
    /// the writer's item lifetime `'a` (mutable references are invariant, so
    /// the lifetime must be named explicitly rather than elided).
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn children_mut(&mut self) -> &mut [SplitChild<'a>] {
        &mut self.children
    }

    /// The child leaves of the parent with the `RefKey` used when
    /// serializing the child branches themselves, so the `TTree::fLeaves`
    /// array and each child `TBranchElement::fLeaves` share the same reference
    /// keys and ROOT's reference table deduplicates them. The keys are the
    /// ones of the leaf objects attached in the parent `fBranches`
    /// ([`attach_children`](#method.attach_children)), the same objects the
    /// child branches serialize in their own `fLeaves`: the `RefKey::Ptr`
    /// heap address of the leaf for every leaf, including the `kSTLNode`
    /// count leaf of a split `Vec<Inner>` hierarchy (Lot 7c-2: the count
    /// leaf is serialized INLINE in its branch's own `fLeaves`, so it
    /// carries the same `RefKey::Ptr` address key as any other leaf).
    ///
    /// Lot 7c-1: the walk is RECURSIVE through the `kObjectNode` groups —
    /// every terminal leaf branch of the hierarchy contributes one entry
    /// (a `kObjectNode` carries no leaf of its own and is NOT part of
    /// `TTree::fLeaves`, ROOT 6.40.06 probe: `tree->GetListOfLeaves()`).
    pub(crate) fn child_leaf_addresses(&self) -> Vec<(&Leaf, RefKey)> {
        collect_branch_leaves(&self.branch, true)
    }
}

impl<'a> WSplitBranch<'a> {
    /// Build a split branch writer for a flat custom struct `U`.
    ///
    /// Composes [`prepare_split_branch`](split_prepare::WSplitBranch::prepare_split_branch) (the
    /// fallible validation + child build, which mutates nothing on the tree
    /// before it succeeds) and [`from_prepared`](Self::from_prepared) (the
    /// infallible iterator boxing), so [`WriterTree::new_branch`] and
    /// [`WriterTree::new_branch_with_split`] share one source of truth.
    ///
    /// Returns `Err(crate::Error::Format(_))` (never panics, never silently
    /// downgrades) for a non-struct type or for a struct carrying any field
    /// kind that is not a primitive scalar, a 1D fixed-size array of
    /// primitives, a `std::string` or a 1D `std::vector` of
    /// primitives/`std::string` (Lot 7b: nested struct fields are still
    /// rejected).
    pub(crate) fn new<U>(
        name: &str,
        it: impl Iterator<Item = U> + 'a,
        tree: &mut WriterTree<'a>,
        split_level: i32,
    ) -> crate::Result<Self>
    where
        U: Marshaler + 'a,
    {
        let mut prepared = Self::prepare_split_branch::<U>(name, tree, split_level)?;
        // Apply the buffered streamer infos only once the whole build
        // succeeded (Lot 7c-3).
        for si in prepared.take_streamers() {
            tree.add_streamer(si);
        }
        Ok(Self::from_prepared(prepared, it))
    }

    /// Finish a prepared split branch by boxing the type-erased iterator
    /// (Lot 7c-3): the infallible half of [`WSplitBranch::new`].
    ///
    /// The iterator is consumed EXACTLY once, here: [`WriterTree::new_branch`]
    /// calls [`prepare_split_branch`](split_prepare::WSplitBranch::prepare_split_branch) first (which
    /// never touches the iterator) and only on success passes the iterator to
    /// this method, so the fallback path (`WBranch::new`) consumes the very
    /// same iterator in the other branch of the dispatch.
    pub(crate) fn from_prepared<U>(
        prepared: PreparedSplitBranch<'a>,
        it: impl Iterator<Item = U> + 'a,
    ) -> Self
    where
        U: Marshaler + 'a,
    {
        Self {
            branch: prepared.branch,
            children: prepared.children,
            iterator: Box::new(TypedSplitFieldIter { iter: it }),
            class_name: prepared.class_name,
            split_level: prepared.split_level,
            tree_name: prepared.tree_name,
            seek_pdir: 0,
        }
    }

    /// Write one entry: pull the next struct item and push every field to its
    /// child branch. Returns the number of bytes written to the baskets, or
    /// `None` when the iterator is exhausted.
    ///
    /// The type-erased iterator and the children are `mem::swap`ped out of
    /// `self` for the duration of the pull (and swapped back afterwards), so
    /// the iterator's `split` / `children` arguments can borrow both without
    /// conflicting borrows on `self`.
    pub(crate) fn write(
        &mut self,
        _tree: &mut WriterTree<'a>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<Option<i32>> {
        self.seek_pdir = seek_pdir;

        // Pull the next struct item through the type-erased field iterator:
        // the entry bytes are pushed to each child branch's current basket
        // (creating a new one on demand) and the child branch/leaf
        // bookkeeping (entries, offsets, basket_size overflow) is updated.
        let mut iterator = std::mem::replace(&mut self.iterator, Box::new(NeverSplitFieldIter));
        let mut children = std::mem::take(&mut self.children);
        let ret = iterator.fill_next(self, file, seek_pdir, &mut children);
        // ROOT's split parent counts its entries (`TBranchElement::FillImpl`
        // does `++fEntries` for a split parent with sub-branches), so the
        // parent branch carries the number of entries written.
        let entries = children.first().map(|c| c.entries()).unwrap_or(0);
        self.branch.tbranch_mut().entries = entries;
        self.iterator = iterator;
        self.children = children;

        ret
    }

    /// Push one already-available struct item into every child branch basket.
    pub(crate) fn push_item<U: Marshaler>(
        &mut self,
        item: &U,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        self.seek_pdir = seek_pdir;
        let mut children = std::mem::take(&mut self.children);
        let mut total = 0i32;
        let res = (|| {
            for (idx, child) in children.iter_mut().enumerate() {
                total += write_split_child(idx, child, item, &[], self, file, seek_pdir)?;
            }
            Ok(total)
        })();
        let entries = children.first().map(|c| c.entries()).unwrap_or(0);
        self.branch.tbranch_mut().entries = entries;
        self.children = children;
        res
    }

    /// Flush every child branch's current basket (called at tree close).
    pub(crate) fn flush_children(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        for child in self.children.iter_mut() {
            child.flush_child(file)?;
        }
        Ok(())
    }

    /// Re-clone the (now final) child branches into the parent `fBranches`
    /// right before the tree is marshalled (Lot 7a split writing).
    ///
    /// The attachment built by [`WSplitBranch::new`] is a snapshot: entries,
    /// basket bookkeeping and basket byte counts keep accumulating in the
    /// writer's live child branches afterwards, so the attachment is stale by
    /// the time the tree is serialized. This method refreshes it (after every
    /// child basket has been flushed) so the marshalled parent carries the
    /// final child branch state, and the tree's `fLeaves` array references
    /// the same clone leaf objects (`child_leaf_addresses`).
    pub(crate) fn attach_children(&mut self) {
        let attached: Vec<Branch> = self.children.iter().map(split_child_branch).collect();
        self.branch.set_branches(attached);
    }
}

impl SplitChild<'_> {
    /// The serialized `Branch` of this child (a leaf branch writer for a
    /// `Leaf` child, the `kObjectNode` branch itself for a `Group`, the
    /// `kSTLNode` count branch for a `StlVec`).
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn branch(&self) -> &Branch {
        match self {
            SplitChild::Leaf { child, .. } => child.branch(),
            SplitChild::Group { branch, .. } => branch,
            SplitChild::StlVec { count_branch, .. } => count_branch.branch(),
        }
    }
}

/// Propagate the maximum element count of a split `Vec<Inner>` column to the
/// ROOT `fMaximum` of its `TBranchElement` (Lot 7c-2).
///
/// ROOT bounds the container size its read path accepts by `fMaximum`
/// (`TBranchElement::ReadLeaves`: `if ((n < 0) || (n > fMaximum)) Error(...)`
/// in root-6.40.06 `TBranchElement.cxx:4353`), and
/// `TLeafElement::GetMaximum()` simply delegates to the owning branch
/// (`TLeafElement.h:57`), so ONE write per branch covers both the branch and
/// its leaf: `TLeaf` itself has no serialized `fMaximum` and
/// `TLeaf::GetMaximum()` is hardcoded `return 0` (`TLeaf.h:137`).
pub(crate) fn sync_stl_max_len(branch: &mut WBranch<'_>, max_len: i32) -> crate::riofs::Result<()> {
    match branch.branch_mut_element() {
        Some(el) => {
            el.set_maximum(max_len);
            Ok(())
        }
        None => Err(crate::Error::Format(format!(
            "WBranch: split Vec<Inner> column '{}' is not a TBranchElement, \
             cannot sync its ROOT fMaximum",
            branch.branch().name()
        ))),
    }
}

/// Type-erased per-entry iterator of a split branch: pulls one struct item
/// from the underlying typed iterator and pushes every field to its child
/// branch basket.
trait SplitFieldIter {
    fn fill_next(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        children: &mut [SplitChild<'_>],
    ) -> crate::riofs::Result<Option<i32>>;
}

/// Adapter erasing the item type of a typed iterator of [Marshaler] struct
/// items for a split branch. Each entry is pushed to every child branch in
/// field order through `Marshaler::marshal_field`.
struct TypedSplitFieldIter<I>
where
    I: Iterator,
{
    iter: I,
}

impl<I> SplitFieldIter for TypedSplitFieldIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    fn fill_next(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        children: &mut [SplitChild<'_>],
    ) -> crate::riofs::Result<Option<i32>> {
        let Some(item) = self.iter.next() else {
            return Ok(None);
        };
        let mut total = 0i32;
        for (idx, child) in children.iter_mut().enumerate() {
            let n = write_split_child(idx, child, &item, &[], split, file, seek_pdir)?;
            total += n;
        }
        Ok(Some(total))
    }
}
