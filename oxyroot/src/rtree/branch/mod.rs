mod jagged;
#[cfg(feature = "parallel")]
mod parallel;
mod tbranch;
pub(crate) mod tbranch_element;
mod tbranch_props;

pub(crate) mod wbranch;

pub use jagged::{JaggedBatch, StringBatch};

#[cfg(test)]
pub(crate) use crate::rtree::branch::tbranch::MIN_BASKET_SIZE;
pub(crate) use crate::rtree::branch::tbranch::TBranch;
pub(crate) use crate::rtree::branch::tbranch::{DEFAULT_BASKET_SIZE, clamp_basket_size};
pub(crate) use crate::rtree::branch::tbranch_element::TBranchElement;
use std::fmt::Debug;

use crate::error::TypeMismatchError;
use crate::rbytes::UnmarshalerInto;
use crate::rbytes::rbuffer::{RBuffer, RBufferRefsItem};
use crate::riofs::file::{RootFileReader, RootFileStreamerInfoContext};
use crate::root::traits::{Named, Object};

use crate::rtree::streamer_type::type_name_cpp_to_rust;
use crate::rtypes::FactoryItemRead;
use log::trace;
use std::collections::HashMap;
use std::marker::PhantomData;

/// Contiguous per-entry buffer for `IrregularSized` baskets: one shared
/// `data` buffer plus a `(start, end)` range per entry, avoiding the
/// per-entry `Vec<u8>` allocation and `memcpy` of a `Vec<Vec<u8>>`.
///
/// All slicing goes through [`FlatChunks::get`], which is bounds-checked and
/// never panics on empty, zero-length or out-of-bounds ranges.
#[derive(Debug, Default)]
pub(crate) struct FlatChunks {
    data: Vec<u8>,
    ranges: Vec<(usize, usize)>,
}

impl FlatChunks {
    #[inline]
    pub(crate) fn new(data: Vec<u8>, ranges: Vec<(usize, usize)>) -> Self {
        Self { data, ranges }
    }

    #[inline]
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    /// Borrow entry `idx` as a slice, or `None` when `idx` is out of bounds
    /// or the stored range is invalid (start > end, end > data.len()).
    #[inline]
    pub(crate) fn get(&self, idx: usize) -> Option<&[u8]> {
        let &(start, end) = self.ranges.get(idx)?;
        self.data.get(start..end)
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.ranges.len()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

pub(crate) enum BranchChunks {
    RegularSized((i32, i32, Vec<u8>)),
    IrregularSized((i32, FlatChunks, i32)), // _,_, header_bytes
}

enum ActiveBasket {
    Regular {
        buf: Vec<u8>,
        pos: i64,
        remaining: i32,
        refs: BasketRefs,
    },
    Irregular {
        chunks: FlatChunks,
        idx: usize,
        header_bytes: i32,
    },
}

type BasketRefs = Option<HashMap<i64, RBufferRefsItem>>;

struct StreamingBasketIter<I, F, T> {
    chunks: I,
    active: Option<ActiveBasket>,
    func: F,
    marker: PhantomData<fn() -> T>,
}

impl<I, F, T> StreamingBasketIter<I, F, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    F: Fn(&mut RBuffer) -> crate::Result<T>,
{
    fn new(chunks: I, func: F) -> Self {
        Self {
            chunks,
            active: None,
            func,
            marker: PhantomData,
        }
    }
}

impl<I, F, T> Iterator for StreamingBasketIter<I, F, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    F: Fn(&mut RBuffer) -> crate::Result<T>,
{
    type Item = crate::Result<T>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.active.as_mut() {
                Some(ActiveBasket::Regular {
                    buf,
                    pos,
                    remaining,
                    refs,
                }) => {
                    let (result, new_pos) = {
                        let mut r = RBuffer::new(buf, 0);
                        r.set_pos(*pos);
                        if refs.is_some() {
                            r.swap_refs(refs);
                        }
                        let result = (self.func)(&mut r);
                        if r.has_refs() {
                            r.swap_refs(refs);
                        }
                        (result, r.pos())
                    };
                    *pos = new_pos;
                    *remaining -= 1;
                    // Drop the basket buffer as soon as it is exhausted (or a
                    // decode error stops it) so memory is freed promptly.
                    if result.is_err() || *remaining == 0 {
                        self.active = None;
                    }
                    return Some(result);
                }
                Some(ActiveBasket::Irregular {
                    chunks,
                    idx,
                    header_bytes,
                }) => {
                    let Some(entry_buf) = chunks.get(*idx) else {
                        self.active = None;
                        continue;
                    };
                    *idx += 1;
                    let result = {
                        let mut r = RBuffer::new(entry_buf, 0);
                        r.set_skip_header(Some(*header_bytes));
                        (self.func)(&mut r)
                    };
                    return Some(result);
                }
                None => match self.chunks.next()? {
                    Err(e) => return Some(Err(e)),
                    Ok(BranchChunks::RegularSized((n, _chunk_size, buf))) => {
                        if n <= 0 {
                            continue;
                        }
                        self.active = Some(ActiveBasket::Regular {
                            buf,
                            pos: 0,
                            remaining: n,
                            refs: None,
                        });
                    }
                    Ok(BranchChunks::IrregularSized((_n, data_chuncked, header_bytes))) => {
                        trace!(
                            ";Branch.try_get_baskets.unzip.IrregularSized.start.header_bytes:{:?}",
                            header_bytes
                        );
                        if data_chuncked.is_empty() {
                            continue;
                        }
                        self.active = Some(ActiveBasket::Irregular {
                            chunks: data_chuncked,
                            idx: 0,
                            header_bytes,
                        });
                    }
                },
            }
        }
    }
}

/// Yield items from `iter`, stopping immediately after the first `Err` so
/// downstream consumers never observe shifted entries after a basket failure.
pub(crate) fn stop_after_err<'a, T: 'a>(
    mut iter: impl Iterator<Item = crate::Result<T>> + 'a,
) -> impl Iterator<Item = crate::Result<T>> + 'a {
    let mut stopped = false;
    std::iter::from_fn(move || {
        if stopped {
            return None;
        }
        match iter.next() {
            Some(Ok(v)) => Some(Ok(v)),
            Some(Err(e)) => {
                stopped = true;
                Some(Err(e))
            }
            None => None,
        }
    })
}

// ---------------------------------------------------------------------------
// FixedSliceBasketIter: zero-`RBuffer` fast path for fixed-size primitives
// in `RegularSized` baskets.
// ---------------------------------------------------------------------------

/// Fast-path basket iterator for fixed-size primitive types (`T` with
/// `T::fixed_wire_size().is_some()`).
///
/// Decodes contiguous big-endian `RegularSized` basket slices directly via
/// [`UnmarshalerInto::decode_fixed`] without constructing an [`RBuffer`] per
/// element. Falls back to the exact [`StreamingBasketIter`] `RBuffer`-based
/// stepping for:
///
/// * truncated `RegularSized` baskets (not enough bytes for all `n` entries),
/// * `IrregularSized` baskets (per-entry `RBuffer` with `header_bytes`),
/// * chunk-level errors (propagated as `Some(Err(e))`, iteration continues).
///
/// Error semantics match [`StreamingBasketIter`] exactly:
/// * chunk `Some(Err(e))` → yield `Err(e)`, iteration continues;
/// * `Regular` decode error → yield `Err`, drop basket, next chunk;
/// * `Irregular` decode error → yield `Err`, stay active.
///
/// When a fallback basket is exhausted (all its entries decoded, or its chunk
/// vector drained), `next_slow` falls through and pulls the next chunk, so
/// every basket of the column is read; iteration ends only once the chunk
/// iterator itself is exhausted.
struct FixedSliceBasketIter<I, T> {
    chunks: I,
    /// Fast-path buffer: truncated to `n * elem_size` so trailing basket
    /// padding is never read.
    buf: Vec<u8>,
    /// Entry boundary offset/buffer for fast batch decoding (`FixedBatchIter`).
    offset: usize,
    /// Entries remaining in the current fast-path basket.
    remaining: i32,
    /// Fallback basket for truncated `RegularSized` or `IrregularSized`
    /// baskets, stepped with the exact `RBuffer` logic of `StreamingBasketIter`.
    fallback: Option<ActiveBasket>,
    _marker: PhantomData<fn() -> T>,
}

impl<I, T> FixedSliceBasketIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    fn new(chunks: I) -> Self {
        Self {
            chunks,
            buf: Vec::new(),
            offset: 0,
            remaining: 0,
            fallback: None,
            _marker: PhantomData,
        }
    }

    /// Decode one element from the fast-path buffer at `self.offset`.
    #[inline]
    fn decode_fast(&mut self) -> Option<crate::Result<T>> {
        let elem_size = T::fixed_wire_size()?;
        let next_offset = self.offset.checked_add(elem_size)?;
        let slice = self.buf.get(self.offset..next_offset)?;
        let val = T::decode_fixed(slice)?;
        self.offset = next_offset;
        self.remaining -= 1;
        if self.remaining == 0 {
            self.buf.clear();
            self.offset = 0;
        }
        Some(Ok(val))
    }

    /// Step the fallback `ActiveBasket` using the exact `RBuffer` logic of
    /// `StreamingBasketIter`, decoding via `UnmarshalerInto::unmarshal_into`.
    fn step_fallback(&mut self) -> Option<crate::Result<T>> {
        match self.fallback.as_mut() {
            Some(ActiveBasket::Regular {
                buf,
                pos,
                remaining,
                refs,
            }) => {
                let (result, new_pos) = {
                    let mut r = RBuffer::new(buf, 0);
                    r.set_pos(*pos);
                    if refs.is_some() {
                        r.swap_refs(refs);
                    }
                    let result = T::unmarshal_into(&mut r);
                    if r.has_refs() {
                        r.swap_refs(refs);
                    }
                    (result, r.pos())
                };
                *pos = new_pos;
                *remaining -= 1;
                if result.is_err() || *remaining == 0 {
                    self.fallback = None;
                }
                Some(result)
            }
            Some(ActiveBasket::Irregular {
                chunks,
                idx,
                header_bytes,
            }) => {
                match chunks.get(*idx) {
                    Some(entry_buf) => {
                        *idx += 1;
                        let result = {
                            let mut r = RBuffer::new(entry_buf, 0);
                            r.set_skip_header(Some(*header_bytes));
                            T::unmarshal_into(&mut r)
                        };
                        Some(result)
                    }
                    None => {
                        self.fallback = None;
                        // Signal exhaustion; caller loops to pull next chunk.
                        None
                    }
                }
            }
            None => None,
        }
    }

    /// Cold path: pull the next chunk or step the fallback.
    #[cold]
    #[inline(never)]
    fn next_slow(&mut self) -> Option<crate::Result<T>> {
        // If a fallback basket is active, step it; if exhausted, fall through
        // to pull the next chunk.
        if let Some(item) = self.step_fallback() {
            return Some(item);
        }

        // Pull the next chunk.
        let elem_size = T::fixed_wire_size()?;

        loop {
            match self.chunks.next()? {
                Err(e) => return Some(Err(e)),
                Ok(BranchChunks::RegularSized((n, _chunk_size, mut buf))) => {
                    if n <= 0 {
                        continue;
                    }
                    let needed = (n as usize).checked_mul(elem_size);
                    match needed {
                        Some(len) if len <= buf.len() => {
                            // Fast path: truncate to exactly n*elem_size so
                            // trailing basket padding is never read.
                            buf.truncate(len);
                            self.buf = buf;
                            self.offset = 0;
                            self.remaining = n;
                            // Decode the first element immediately.
                            return self.decode_fast();
                        }
                        _ => {
                            // Truncated basket or overflow: fall back to
                            // RBuffer-based stepping for exact error semantics.
                            self.fallback = Some(ActiveBasket::Regular {
                                buf,
                                pos: 0,
                                remaining: n,
                                refs: None,
                            });
                            return self.step_fallback();
                        }
                    }
                }
                Ok(BranchChunks::IrregularSized((_n, data_chuncked, header_bytes))) => {
                    if data_chuncked.is_empty() {
                        continue;
                    }
                    self.fallback = Some(ActiveBasket::Irregular {
                        chunks: data_chuncked,
                        idx: 0,
                        header_bytes,
                    });
                    return self.step_fallback();
                }
            }
        }
    }
}

impl<I, T> Iterator for FixedSliceBasketIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    type Item = crate::Result<T>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // Fast path: try to decode from the buffered slice.
        if self.remaining > 0
            && let Some(result) = self.decode_fast()
        {
            return Some(result);
        }
        // Cold path: pull next chunk or step fallback.
        self.next_slow()
    }
}

/// Rust equivalent of [`TBranch`](https://root.cern/doc/master/classTBranch.html)
/// or [`TBranchElement`](https://root.cern/doc/master/classTBranchElement.html) (ie column) of a TTree
///
/// Choice between `TBranch` or `TBranchElement` is done when Root file is read.
/// [Branch] should not be constructed by user but accessed via [`ReaderTree::branch`](crate::ReaderTree::branch)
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

// impl Debug for Branch {
//     fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
//         match self {
//             Branch::Base(_) => f.write_str("TBranch{")?,
//             Branch::Element(_) => f.write_str("TBranchElement{")?,
//         };
//         f.write_str(format!("name: {}", self.name()).as_str())?;
//         f.write_str(format!("item_t: {}", self.item_type_name()).as_str())?;
//         f.write_str("}")
//     }
// }

impl Branch {
    pub(crate) fn tbranch(&self) -> &TBranch {
        match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        }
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
            Box::new(self.get_baskets_buffer().flat_map(move |chunk| {
                match chunk {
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
                                // if buf.is_empty() {
                                //     return T::default();
                                // }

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
                }
            }))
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

pub struct ZiperBranches<'a, T> {
    _branches: &'a Vec<Branch>,
    phantom: PhantomData<T>,
    iterators: Vec<Box<dyn Iterator<Item = BranchChunks> + 'a>>,
    output_buffers: Vec<Option<BranchChunks>>,
    current_size: Vec<usize>,
    nb_entries: Vec<i32>,
}

impl<'a, T> ZiperBranches<'a, T> {
    pub fn new(branches: &'a Vec<Branch>, _nb_entries: u32) -> Self {
        let mut v = Vec::new();
        // let mut v: Vec<dyn Iterator<Item = (u32, i32, Vec<u8>)>> = Vec::new();
        for branch in branches {
            let tbranch: &TBranch = branch.into();
            let data = tbranch.get_baskets_buffer();

            // let b = data.collect::<Vec<_>>();
            //
            // trace!("b = {:?}", b);

            // todo!();

            v.push(data);

            // let d = data as &dyn Iterator<Item = (u32, i32, Vec<u8>)>;
            // v.push(Box::new(data));
        }

        // todo!();

        ZiperBranches {
            _branches: branches,
            phantom: Default::default(),
            iterators: v,
            output_buffers: Vec::new(),
            current_size: Default::default(),
            nb_entries: Default::default(),
        }
    }
}

impl<'a, T> ZiperBranches<'a, T> {
    fn fill_output(&mut self) {
        for it_branch in &mut self.iterators {
            if let Some(chunk) = it_branch.next() {
                // let (n, chunk_size, buf) = data;
                // trace!("n = {}", n);

                let n = match chunk {
                    BranchChunks::RegularSized((n, _, _)) => n,
                    BranchChunks::IrregularSized((n, _, _)) => n,
                };

                self.output_buffers.push(Some(chunk));
                self.nb_entries.push(n);
                self.current_size.push(0);
            }
        }
    }

    fn fill_output_one_branch(&mut self, num_branch: usize) {
        trace!("self.fill_output_one_branch, num_branch = {}", num_branch);

        let it_branch = &mut self.iterators[num_branch];
        if let Some(chunk) = it_branch.next() {
            let n = match chunk {
                BranchChunks::RegularSized((n, _, _)) => n,
                BranchChunks::IrregularSized((n, _, _)) => n,
            };

            trace!("n = {}", n);

            self.output_buffers[num_branch] = Some(chunk);
            self.nb_entries[num_branch] = n;
            self.current_size[num_branch] = 0;
        }
    }
}

impl<'a, T> Iterator for ZiperBranches<'a, T> {
    type Item = (u32, i32, Vec<u8>);

    fn next(&mut self) -> Option<Self::Item> {
        // let mut ret = Vec::new();

        if self.output_buffers.is_empty() {
            trace!("self.output_buffers.is_empty()");
            self.fill_output();
        }

        if self.output_buffers.is_empty() {
            return None;
        }

        for b in &self.output_buffers {
            if b.is_none() {
                return None;
            }
        }

        let mut size = 0_usize;
        for par in &self.output_buffers {
            let Some(par) = par else {
                return None;
            };
            let s = match par {
                BranchChunks::RegularSized((_, s, _)) => *s,
                BranchChunks::IrregularSized(_) => {
                    todo!()
                }
            };
            size += s as usize;
        }
        // let mut outbuf = vec![0 as u8; size];

        let mut outbuf: Vec<u8> = Vec::with_capacity(size);

        // for (ib, bbuffer) in enumerate(&self.output_buffers) {
        for ib in 0..self.current_size.len() {
            let Some(chunk) = &self.output_buffers[ib] else {
                return None;
            };
            let (chunk_size, buf) = match chunk {
                BranchChunks::RegularSized((_, c, b)) => (c, b),
                BranchChunks::IrregularSized(_) => {
                    todo!()
                }
            };

            let csize = *chunk_size as usize;
            let begin = self.current_size[ib] * csize;
            let end = (self.current_size[ib] + 1) * csize;

            let mut ibuffer = buf[begin..end].to_vec();
            outbuf.append(&mut ibuffer);

            self.current_size[ib] += 1;

            // trace!(
            //     "self.current_size = {:?}, self.nb_entries = {:?}",
            //     self.current_size,
            //     self.nb_entries
            // );

            if self.current_size[ib] == self.nb_entries[ib] as usize {
                self.output_buffers[ib] = None;

                self.fill_output_one_branch(ib);
            }
        }

        Some((0, size as i32, outbuf))
    }
}

struct TryZiperBranches<'a> {
    iterators: Vec<Box<dyn Iterator<Item = crate::Result<BranchChunks>> + 'a>>,
    output_buffers: Vec<Option<BranchChunks>>,
    current_size: Vec<usize>,
    nb_entries: Vec<i32>,
    stopped: bool,
}

impl<'a> TryZiperBranches<'a> {
    fn new(branches: &'a [Branch]) -> Self {
        let iterators = branches
            .iter()
            .map(|branch| branch.try_get_baskets_buffer())
            .collect();
        Self {
            iterators,
            output_buffers: Vec::new(),
            current_size: Vec::new(),
            nb_entries: Vec::new(),
            stopped: false,
        }
    }

    fn fill_output(&mut self) -> crate::Result<()> {
        for it_branch in &mut self.iterators {
            if let Some(chunk) = it_branch.next() {
                let chunk = chunk?;
                let n = match chunk {
                    BranchChunks::RegularSized((n, _, _)) => n,
                    BranchChunks::IrregularSized((n, _, _)) => n,
                };
                self.output_buffers.push(Some(chunk));
                self.nb_entries.push(n);
                self.current_size.push(0);
            }
        }
        Ok(())
    }

    fn fill_output_one_branch(&mut self, num_branch: usize) -> crate::Result<()> {
        let it_branch = &mut self.iterators[num_branch];
        if let Some(chunk) = it_branch.next() {
            let chunk = chunk?;
            let n = match chunk {
                BranchChunks::RegularSized((n, _, _)) => n,
                BranchChunks::IrregularSized((n, _, _)) => n,
            };
            self.output_buffers[num_branch] = Some(chunk);
            self.nb_entries[num_branch] = n;
            self.current_size[num_branch] = 0;
        }
        Ok(())
    }
}

impl Iterator for TryZiperBranches<'_> {
    type Item = crate::Result<(u32, i32, Vec<u8>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stopped {
            return None;
        }

        if self.output_buffers.is_empty()
            && let Err(e) = self.fill_output()
        {
            self.stopped = true;
            return Some(Err(e));
        }

        if self.output_buffers.is_empty() {
            return None;
        }

        for b in &self.output_buffers {
            if b.is_none() {
                return None;
            }
        }

        let mut size = 0_usize;
        for par in &self.output_buffers {
            let Some(par) = par else {
                return None;
            };
            let s = match par {
                BranchChunks::RegularSized((_, s, _)) => *s,
                BranchChunks::IrregularSized(_) => {
                    self.stopped = true;
                    return Some(Err(crate::error::Error::Format(
                        "zipped irregular-sized branches are not supported".to_string(),
                    )));
                }
            };
            let Ok(s_usize) = usize::try_from(s) else {
                self.stopped = true;
                return Some(Err(crate::error::Error::Format(format!(
                    "negative chunk size {s} in zipped branch"
                ))));
            };
            size = match size.checked_add(s_usize) {
                Some(v) => v,
                None => {
                    self.stopped = true;
                    return Some(Err(crate::error::Error::Format(
                        "chunk size overflow in zipped branch".to_string(),
                    )));
                }
            };
        }

        let mut outbuf: Vec<u8> = Vec::with_capacity(size);

        for ib in 0..self.current_size.len() {
            let Some(chunk) = &self.output_buffers[ib] else {
                return None;
            };
            let (chunk_size, buf) = match chunk {
                BranchChunks::RegularSized((_, c, b)) => (*c, b),
                BranchChunks::IrregularSized(_) => {
                    self.stopped = true;
                    return Some(Err(crate::error::Error::Format(
                        "zipped irregular-sized branches are not supported".to_string(),
                    )));
                }
            };

            let Ok(csize) = usize::try_from(chunk_size) else {
                self.stopped = true;
                return Some(Err(crate::error::Error::Format(format!(
                    "negative chunk size {chunk_size} in zipped branch"
                ))));
            };
            let begin = self.current_size[ib] * csize;
            let end = (self.current_size[ib] + 1) * csize;

            let Some(slice) = buf.get(begin..end) else {
                self.stopped = true;
                return Some(Err(crate::error::Error::Format(format!(
                    "zipped branch slice [{begin}..{end}] out of range (buf len {})",
                    buf.len()
                ))));
            };
            outbuf.extend_from_slice(slice);

            self.current_size[ib] += 1;

            if self.current_size[ib] == self.nb_entries[ib] as usize {
                self.output_buffers[ib] = None;
                if let Err(e) = self.fill_output_one_branch(ib) {
                    self.stopped = true;
                    return Some(Err(e));
                }
            }
        }

        Some(Ok((0, size as i32, outbuf)))
    }
}

#[cfg(test)]
mod tests;
