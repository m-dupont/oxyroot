mod chunks;
mod fixed_iter;
mod iter;
mod jagged;
#[cfg(feature = "parallel")]
mod parallel;
mod tbranch;
pub(crate) mod tbranch_element;
mod tbranch_props;
mod zipper;

pub(crate) mod wbranch;

pub(crate) use chunks::{BranchChunks, FlatChunks};
use fixed_iter::FixedSliceBasketIter;
use iter::StreamingBasketIter;
pub(crate) use iter::stop_after_err;
pub use jagged::{JaggedBatch, StringBatch};
use zipper::TryZiperBranches;
pub(crate) use zipper::ZiperBranches;

#[cfg(test)]
pub(crate) use crate::rtree::branch::tbranch::MIN_BASKET_SIZE;
pub(crate) use crate::rtree::branch::tbranch::TBranch;
pub(crate) use crate::rtree::branch::tbranch::{DEFAULT_BASKET_SIZE, clamp_basket_size};
pub(crate) use crate::rtree::branch::tbranch_element::TBranchElement;
use std::fmt::Debug;

use crate::error::TypeMismatchError;
use crate::rbytes::UnmarshalerInto;
use crate::rbytes::rbuffer::RBuffer;
use crate::riofs::file::{RootFileReader, RootFileStreamerInfoContext};
use crate::root::traits::{Named, Object};

use crate::rtree::streamer_type::type_name_cpp_to_rust;
use crate::rtypes::FactoryItemRead;
use log::trace;

/// Rust equivalent of [`TBranch`](https://root.cern/doc/master/classTBranch.html)
/// or [`TBranchElement`](https://root.cern/doc/master/classTBranchElement.html) (i.e. a column) of a `TTree`.
///
/// The choice between `TBranch` and `TBranchElement` is made when the ROOT file is read.
/// [`Branch`] values are obtained from [`ReaderTree::branch`](crate::ReaderTree::branch).
///
/// Main read entry points:
/// - [`Branch::as_iter`] — entry-by-entry iterator yielding `Result<T>`
/// - [`Branch::as_iter_range`] — direct basket-seeking slice over an entry range
/// - [`Branch::as_batch_iter`] — batched chunks (`Vec<T>`) for scalars and fixed arrays
/// - [`Branch::as_jagged_iter`] — contiguous [`JaggedBatch`] view for `Vec<T>` columns
/// - [`Branch::as_string_batch_iter`] — contiguous [`StringBatch`] view for `String` columns
/// - With `features = ["parallel"]`: `as_par_iter`, `as_par_iter_range`,
///   `as_par_batch_iter`, and `par_collect` decode baskets concurrently via `rayon`.
#[derive(Debug, Clone)]
pub enum Branch {
    Base(TBranch),
    Element(TBranchElement),
}

impl TryFrom<Box<dyn FactoryItemRead>> for Branch {
    type Error = crate::rbytes::Error;

    fn try_from(obj: Box<dyn FactoryItemRead>) -> crate::rbytes::Result<Self> {
        let class = obj.class().to_string();
        match class.as_str() {
            "TBranch" => obj
                .downcast::<TBranch>()
                .map(|b| Branch::Base(*b))
                .map_err(|_| {
                    crate::rbytes::Error::Format(
                        "failed to downcast TBranch factory object".to_string(),
                    )
                }),
            "TBranchElement" => obj
                .downcast::<TBranchElement>()
                .map(|b| Branch::Element(*b))
                .map_err(|_| {
                    crate::rbytes::Error::Format(
                        "failed to downcast TBranchElement factory object".to_string(),
                    )
                }),
            other => Err(crate::rbytes::Error::Format(format!(
                "unsupported branch class `{other}` (expected `TBranch` or `TBranchElement`)"
            ))),
        }
    }
}

impl Branch {
    pub(crate) fn tbranch(&self) -> &TBranch {
        match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        }
    }

    pub(crate) fn basket_entry_bounds(&self) -> &[i64] {
        &self.tbranch().basket_entry
    }

    /// Mutable access to the underlying [`TBranch`] (Lot 7a split writing):
    /// used by the split writer to attach the finalized child branches to the
    /// parent `fBranches` so the tree-level `fLeaves` entries and the child
    /// `fLeaves` entries serialize at the SAME addresses (ROOT reference-table
    /// dedup).
    pub(crate) fn tbranch_mut(&mut self) -> &mut TBranch {
        match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &mut be.branch,
        }
    }

    /// Borrow the [`TBranchElement`] backing this branch, or `None` for a
    /// plain [`TBranch`] (Lot 7c-2 split `Vec<Inner>` writing): the split
    /// writer reads a `kSTLMemberNode` column's ROOT `fID` (the element
    /// field index) back through it when marshaling an entry.
    pub(crate) fn tbranch_element(&self) -> Option<&TBranchElement> {
        match self {
            Branch::Element(be) => Some(be),
            Branch::Base(_) => None,
        }
    }

    /// Mutable access to the [`TBranchElement`] backing this branch, or
    /// `None` for a plain [`TBranch`] (Lot 7c-2 split `Vec<Inner>` writing):
    /// used to sync the ROOT `fMaximum` of a `kSTLNode` / `kSTLMemberNode`
    /// column before it is serialized.
    pub(crate) fn tbranch_element_mut(&mut self) -> Option<&mut TBranchElement> {
        match self {
            Branch::Element(be) => Some(be),
            Branch::Base(_) => None,
        }
    }

    /// The synthetic reference key this branch is serialized under when it
    /// must be back-referenced (Lot 7c-2 split `Vec<Inner>` writing), `None`
    /// for a plain [`TBranch`] or any branch that is not part of a split
    /// `Vec<Inner>` hierarchy. `TBranch::marshal` / `WriterTree::marshal`
    /// push such a branch under this key instead of its heap address, so the
    /// bare 4-byte back-reference words of the `kSTLMemberNode` columns
    /// resolve through the `WBuffer` reference table.
    pub(crate) fn self_ref_key(&self) -> Option<crate::rbytes::wbuffer::RefKey> {
        match self {
            Branch::Element(be) => be.self_ref_key(),
            Branch::Base(_) => None,
        }
    }

    pub fn name(&self) -> &str {
        let b: &TBranch = self.into();
        b.name()
    }

    /// Return the class name of the branch, ie TBranch or TBranchElement.
    pub fn class(&self) -> &str {
        match &self {
            Branch::Base(b) => b.class(),
            Branch::Element(e) => e.class(),
        }
    }

    /// C++ type contained in this branch.
    pub fn item_type_name(&self) -> String {
        match self {
            Branch::Base(bb) => bb.item_type_name(),
            Branch::Element(be) => be.item_type_name(),
        }
    }

    /// Rust equivalent of C++ type returned by [`item_type_name`](crate::Branch::item_type_name)
    pub fn interpretation(&self) -> String {
        type_name_cpp_to_rust(self.item_type_name().as_str())
    }

    /// Number of entries
    pub fn entries(&self) -> i64 {
        let b: &TBranch = self.into();
        b.entries()
    }

    /// Get iterator over top-level branches
    pub fn branches(&self) -> impl Iterator<Item = &Branch> {
        match self {
            Branch::Base(bb) => bb.branches().iter(),
            Branch::Element(be) => be.branch.branches().iter(),
        }
    }

    /// Get all (recursively) branches in this Branch
    pub fn branches_r(&self) -> Vec<&Branch> {
        let mut v = Vec::new();

        for b in self.branches() {
            v.push(b);
            for bb in b.branches_r() {
                v.push(bb);
            }
        }

        v
    }

    /// search in children branches
    pub fn branch(&self, name: &str) -> Option<&Branch> {
        match self {
            Branch::Base(bb) => bb.branch(name),
            Branch::Element(be) => be.branch.branch(name),
        }
    }

    pub(crate) fn set_top_level(&mut self, v: Option<bool>) {
        match self {
            Branch::Base(bb) => bb.props.is_top_level = v,
            Branch::Element(be) => be.set_is_top_level(v),
        }
    }

    /// Replace the sub-branches (`TBranch::fBranches`) of this branch.
    ///
    /// Used by the Lot 7a split writer to attach the finalized child
    /// `TBranchElement`s to the split parent branch at the first entry, right
    /// before the tree is marshalled.
    pub(crate) fn set_branches(&mut self, branches: Vec<Branch>) {
        self.tbranch_mut().branches = branches;
    }

    pub(crate) fn set_reader(&mut self, reader: Option<RootFileReader>) {
        match self {
            Branch::Base(bb) => bb.set_reader(reader),
            Branch::Element(be) => be.branch.set_reader(reader),
        }
    }

    pub(crate) fn set_streamer_info(&mut self, sinfos: RootFileStreamerInfoContext) {
        match self {
            Branch::Base(bb) => bb.set_streamer_info(sinfos),
            Branch::Element(be) => be.branch.set_streamer_info(sinfos),
        }
    }

    fn get_baskets_buffer(&self) -> Box<dyn Iterator<Item = BranchChunks> + '_> {
        match self {
            Branch::Base(bb) => bb.get_baskets_buffer(),
            Branch::Element(be) => be.get_baskets_buffer(),
        }
    }

    fn try_get_baskets_buffer(&self) -> Box<dyn Iterator<Item = crate::Result<BranchChunks>> + '_> {
        match self {
            Branch::Base(bb) => bb.try_get_baskets_buffer(),
            Branch::Element(be) => be.try_get_baskets_buffer(),
        }
    }

    fn try_get_baskets_buffer_range(
        &self,
        on_disk_range: std::ops::Range<usize>,
        include_embedded: bool,
    ) -> Box<dyn Iterator<Item = crate::Result<BranchChunks>> + '_> {
        match self {
            Branch::Base(bb) => bb.try_get_baskets_buffer_range(on_disk_range, include_embedded),
            Branch::Element(be) => be.try_get_baskets_buffer_range(on_disk_range, include_embedded),
        }
    }

    fn try_get_basket<'a, F, T>(
        &'a self,
        func: F,
    ) -> Box<dyn Iterator<Item = crate::Result<T>> + 'a>
    where
        T: 'a,
        F: Fn(&mut RBuffer) -> crate::Result<T> + 'a,
    {
        trace!("try_get_basket in BRANCH = {}", self.name());

        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };

        trace!(
            "try_get_basket in TBranch = {}, nb_branches = {} nb entries = {}",
            tbranch.name(),
            tbranch.branches().len(),
            tbranch.entries()
        );
        if tbranch.reader().is_none() {
            return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )))));
        }

        let has_own_baskets = !tbranch.basket_seek.is_empty()
            || !tbranch.basket_bytes.is_empty()
            || !tbranch.baskets.is_empty();

        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            Box::new(TryZiperBranches::new(tbranch.branches()).map(move |res| {
                let (_n, _chunk_size, buf) = res?;
                let mut r = RBuffer::new(&buf, 0);
                func(&mut r)
            }))
        } else {
            Box::new(StreamingBasketIter::new(
                self.try_get_baskets_buffer(),
                func,
            ))
        }
    }

    /// Fast-path dispatch for fixed-size primitive types.
    ///
    /// When `T::fixed_wire_size().is_some()`, routes to
    /// [`FixedSliceBasketIter`] for zero-`RBuffer` slice decoding on
    /// `RegularSized` baskets; otherwise falls back to the existing
    /// [`StreamingBasketIter`] path via `try_get_basket`.
    ///
    /// The `TryZiperBranches` zip path (branch with children, no own baskets)
    /// is NOT affected: it yields `Result<(u32, i32, Vec<u8>)>` not
    /// `BranchChunks`, so `FixedSliceBasketIter` cannot serve it. This helper
    /// only replaces the `StreamingBasketIter` else-branch of `try_get_basket`.
    fn try_get_basket_fixed<'a, T>(&'a self) -> Box<dyn Iterator<Item = crate::Result<T>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        trace!("try_get_basket_fixed in BRANCH = {}", self.name());

        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };

        if tbranch.reader().is_none() {
            return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )))));
        }

        let has_own_baskets = !tbranch.basket_seek.is_empty()
            || !tbranch.basket_bytes.is_empty()
            || !tbranch.baskets.is_empty();

        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            // Zip path: TryZiperBranches yields Result<(u32,i32,Vec<u8>)>,
            // not BranchChunks — cannot use FixedSliceBasketIter. Delegate
            // to the closure-based try_get_basket with RBuffer decoding.
            self.try_get_basket(|r| r.read_object_into::<T>())
        } else if T::fixed_wire_size().is_some() {
            // Fast path: fixed-size primitive, use slice decoding.
            Box::new(FixedSliceBasketIter::<_, T>::new(
                self.try_get_baskets_buffer(),
            ))
        } else {
            // Slow path: non-fixed-size type, use RBuffer-based streaming.
            self.try_get_basket(|r| r.read_object_into::<T>())
        }
    }

    /// Low-level basket decoder taking a custom [`RBuffer`] parsing closure.
    ///
    /// # When to use `get_basket` vs [`as_iter`](Self::as_iter)
    ///
    /// Prefer [`as_iter`](Self::as_iter) (or [`as_batch_iter`](Self::as_batch_iter)
    /// / [`as_jagged_iter`](Self::as_jagged_iter) /
    /// [`as_string_batch_iter`](Self::as_string_batch_iter)) for all supported
    /// Rust types: they validate the column type upfront and yield
    /// `Result<T>` instead of panicking.
    ///
    /// Use `get_basket` only when reading a custom/unsplit C++ struct whose
    /// binary layout you decode manually from `&mut RBuffer` (see the crate-level
    /// *Structures* example). Note that `get_basket` panics on I/O,
    /// decompression, or missing-reader errors; it is not fallible.
    pub fn get_basket<'a, F, T>(&'a self, mut func: F) -> impl Iterator<Item = T> + 'a
    where
        T: 'a,
        F: FnMut(&mut RBuffer) -> T + 'a,
    {
        trace!("get_basket in BRANCH = {}", self.name());

        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };

        trace!(
            "get_basket in TBranch = {}, nb_branches = {} nb entries = {}",
            tbranch.name(),
            tbranch.branches().len(),
            tbranch.entries()
        );
        assert!(tbranch.reader().is_some());

        // A split parent / `kSTLNode` branch carries its own basket payload
        // (the `kSTLNode` element-count column of a split `Vec<Inner>`, Lot
        // 7c-2) AND its child branches (`fBranches`: the `kSTLMemberNode`
        // columns, attached by the writer the same way ROOT
        // `TBranchElement::Unroll` attaches them to the STL node). The zip
        // path below is for the opposite case — a branch whose data lives
        // ONLY in its children (an unsplit `kObjectNode` parent) — so a
        // branch with its own baskets must decode its OWN payload, never the
        // zipped children.
        let has_own_baskets = !tbranch.basket_seek.is_empty()
            || !tbranch.basket_bytes.is_empty()
            || !tbranch.baskets.is_empty();

        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            Box::new(
                ZiperBranches::<usize>::new(tbranch.branches(), tbranch.entries() as u32).map(
                    move |(_n, _chunk_size, buf)| {
                        let mut r = RBuffer::new(&buf, 0);
                        func(&mut r)
                    },
                ),
            ) as Box<dyn Iterator<Item = T>>
        } else {
            Box::new(
                self.get_baskets_buffer()
                    .flat_map(move |chunk| match chunk {
                        BranchChunks::RegularSized((n, _chunk_size, buf)) => {
                            let mut r = RBuffer::new(&buf, 0);
                            let mut v = Vec::with_capacity(n as usize);

                            for _i in 0..n {
                                v.push(func(&mut r));
                            }
                            v
                        }
                        BranchChunks::IrregularSized((_n, data_chuncked, header_bytes)) => {
                            trace!(";Branch.get_baskets.unzip.IrregularSized.call:{:?}", true);
                            trace!(
                                ";Branch.get_baskets.unzip.IrregularSized.start.header_bytes:{:?}",
                                header_bytes
                            );

                            (0..data_chuncked.len())
                                .filter_map(|i| data_chuncked.get(i))
                                .map(|buf| {
                                    trace!("buf = {:?}", buf);
                                    trace!(
                                        ";Branch.get_baskets.unzip.IrregularSized.map.buf:{:?}",
                                        buf
                                    );

                                    let mut r = RBuffer::new(buf, 0);
                                    r.set_skip_header(Some(header_bytes));

                                    func(&mut r)
                                })
                                .collect::<Vec<_>>()
                        }
                    }),
            )
        }
    }

    /// Create a fallible iterator over the data of a column (`TBranch`).
    ///
    /// # Errors
    ///
    /// Checks type compatibility upfront and returns
    /// [`Error::TypeMismatch`](crate::error::Error::TypeMismatch) if `T` is
    /// incompatible with the column's C++ type. During iteration, basket I/O,
    /// decompression, and unmarshaling errors are yielded as `Err(...)`
    /// instead of panicking.
    fn check_item_type<T>(&self) -> crate::Result<()>
    where
        T: UnmarshalerInto<Item = T>,
    {
        let ok_typename = match T::classe_name() {
            None => true,
            Some(tys) => tys.contains(&self.item_type_name()),
        };
        if !ok_typename {
            let given = T::classe_name().unwrap_or_default();
            return Err(crate::error::Error::TypeMismatch(Box::new(
                TypeMismatchError {
                    given: format!("one of {:?}", given),
                    expected: self.item_type_name(),
                },
            )));
        }
        Ok(())
    }

    /// Create a fallible, type-checked iterator over the data of this column (`TBranch`).
    ///
    /// This is the default single-value reader. Use one of the sibling methods
    /// when a different trade-off fits better:
    /// - [`as_batch_iter`](Self::as_batch_iter): fastest sequential read for
    ///   scalars and fixed arrays `[T; N]` (yields `Result<Vec<T>>`).
    /// - [`as_jagged_iter`](Self::as_jagged_iter): contiguous offset + value
    ///   buffers ([`JaggedBatch`]) for `Vec<T>` columns.
    /// - [`as_string_batch_iter`](Self::as_string_batch_iter): contiguous offset
    ///   + UTF-8 buffers ([`StringBatch`]) for `String` columns.
    /// - [`as_iter_range`](Self::as_iter_range): read only `start..end`,
    ///   skipping unrelated baskets in `O(log B)`.
    /// - [`as_iter_unchecked`](Self::as_iter_unchecked): skip the upfront C++
    ///   typename check when reading a compatible layout under a different alias.
    /// - [`get_basket`](Self::get_basket): low-level closure decoder over
    ///   `&mut RBuffer` for custom C++ structs.
    /// - With `features = ["parallel"]`: `as_par_iter`, `as_par_iter_range`,
    ///   `as_par_batch_iter`, and `par_collect` decode baskets in parallel via
    ///   `rayon`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::error::Error::TypeMismatch) if `T`
    /// is incompatible with the column's C++ type. Basket I/O, decompression,
    /// and unmarshaling errors during iteration are yielded as `Err(...)`.
    pub fn as_iter<'a, T>(&'a self) -> crate::Result<impl Iterator<Item = crate::Result<T>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.check_item_type::<T>()?;
        Ok(self.try_get_basket_fixed::<T>())
    }

    /// Create a fallible iterator yielding only entries in `range` (`start..end`),
    /// using `fBasketEntry` to read and decompress only the overlapping baskets.
    ///
    /// Out-of-bounds `end` values are clamped to `self.entries()`. If
    /// `range.start >= range.end` or `range.start >= self.entries()`, the
    /// returned iterator is empty and performs zero basket reads.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::error::Error::TypeMismatch) if `T`
    /// is incompatible with the column's C++ type.
    pub fn as_iter_range<'a, T>(
        &'a self,
        range: std::ops::Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<T>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.check_item_type::<T>()?;

        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };

        if tbranch.reader().is_none() {
            let err: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
                Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                    "branch `{}` has no file reader",
                    tbranch.name()
                )))));
            return Ok(err);
        }

        let sel = select_basket_range(
            tbranch.basket_seek.len().min(tbranch.basket_bytes.len()),
            &tbranch.basket_entry,
            !tbranch.baskets.is_empty(),
            tbranch.entries(),
            range.start,
            range.end,
        );

        if sel.take_entries == 0 {
            let empty: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
                Box::new(std::iter::empty());
            return Ok(empty);
        }

        let has_own_baskets = !tbranch.basket_seek.is_empty()
            || !tbranch.basket_bytes.is_empty()
            || !tbranch.baskets.is_empty();

        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            let iter = self
                .try_get_basket(|r| r.read_object_into::<T>())
                .skip(range.start as usize)
                .take(sel.take_entries as usize);
            return Ok(Box::new(iter));
        }

        let chunks = self.try_get_baskets_buffer_range(sel.on_disk, sel.include_embedded);
        let base: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
            if T::fixed_wire_size().is_some() {
                Box::new(FixedSliceBasketIter::<_, T>::new(chunks))
            } else {
                Box::new(StreamingBasketIter::new(chunks, |r| {
                    r.read_object_into::<T>()
                }))
            };
        let ranged = base
            .skip(sel.skip_entries as usize)
            .take(sel.take_entries as usize);
        Ok(Box::new(ranged))
    }

    /// Create a fallible iterator over the data of a column (`TBranch`) without
    /// checking whether `T` matches the column's C++ type.
    ///
    /// Prefer [`as_iter`](Self::as_iter) unless you intentionally need to
    /// bypass the upfront typename check (for example, interpreting a column
    /// whose ROOT typename is unrecognized or custom while knowing its binary
    /// representation matches `T`).
    ///
    /// Basket I/O, decompression, and unmarshaling errors are yielded as `Err(...)`
    /// instead of panicking.
    pub fn as_iter_unchecked<'a, T>(&'a self) -> impl Iterator<Item = crate::Result<T>> + 'a
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.try_get_basket_fixed::<T>()
    }

    pub(crate) fn _streamer_type(&self) -> Option<i32> {
        match self {
            Branch::Base(_bb) => None,
            Branch::Element(be) => Some(be.streamer_type()),
        }
    }
}

/// Result of mapping an entry range `[start, end)` onto a branch's on-disk
/// and embedded baskets using `fBasketEntry`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BasketRangeSelection {
    pub(crate) on_disk: std::ops::Range<usize>,
    pub(crate) include_embedded: bool,
    pub(crate) skip_entries: u64,
    pub(crate) take_entries: u64,
}

pub(crate) fn select_basket_range(
    n_on_disk: usize,
    basket_entry: &[i64],
    has_embedded: bool,
    total_entries: i64,
    start: u64,
    end: u64,
) -> BasketRangeSelection {
    let total = total_entries.max(0) as u64;
    let end = end.min(total);
    if start >= end {
        return BasketRangeSelection {
            on_disk: 0..0,
            include_embedded: false,
            skip_entries: 0,
            take_entries: 0,
        };
    }
    let take_entries = end - start;

    let usable = basket_entry.len() >= n_on_disk
        && basket_entry[..n_on_disk]
            .windows(2)
            .all(|w| w[0] >= 0 && w[1] >= w[0])
        && basket_entry.first().is_none_or(|&e| e >= 0);

    if n_on_disk == 0 || !usable {
        return BasketRangeSelection {
            on_disk: 0..n_on_disk,
            include_embedded: has_embedded,
            skip_entries: start,
            take_entries,
        };
    }

    let on_disk_end = if has_embedded {
        basket_entry
            .get(n_on_disk)
            .copied()
            .filter(|&e| e >= 0)
            .map_or(total, |e| e as u64)
    } else {
        total
    };

    if has_embedded && basket_entry.len() > n_on_disk && start >= on_disk_end {
        return BasketRangeSelection {
            on_disk: 0..0,
            include_embedded: true,
            skip_entries: start - on_disk_end,
            take_entries,
        };
    }

    let entries = &basket_entry[..n_on_disk];
    let first = entries
        .partition_point(|&e| (e as u64) <= start)
        .saturating_sub(1);
    let last_excl = entries
        .partition_point(|&e| (e as u64) < end)
        .max(first + 1)
        .min(n_on_disk);
    let skip_entries = start.saturating_sub(entries[first] as u64);
    let include_embedded = has_embedded && end > on_disk_end;

    BasketRangeSelection {
        on_disk: first..last_excl,
        include_embedded,
        skip_entries,
        take_entries,
    }
}

#[cfg(test)]
mod tests;
