use super::iter::NeverMarshalerIter;
use super::{WBranch, WSplitBranch};
use crate::rtree::wbasket::WBasket;
use crate::{Branch, Marshaler, RootFile};
use log::trace;

impl WBranch<'_> {
    /// Create a child branch writer for a split columnar branch (Lot 7a): the
    /// `TBranchElement` is already built (with its single leaf) by the caller
    /// ([`WSplitBranch::new`]); this writer only carries the basket machinery.
    /// The branch has no type-erased item iterator: entries are pushed field
    /// by field through [`write_split_field_path`](#method.write_split_field_path)
    /// by the split parent.
    pub(crate) fn new_split_child(branch: Branch) -> Self {
        Self {
            branch,
            iterator: Box::new(NeverMarshalerIter),
            basket: None,
            #[cfg(feature = "parallel")]
            pending_baskets: Vec::new(),
            init_error: None,
        }
    }

    /// Ensure a basket exists (creating one on demand if absent) and return a
    /// mutable reference to it.
    fn ensure_split_basket(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<&mut WBasket> {
        if self.basket.is_none() {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            let basket = self.create_new_basket_with_key(key, offset_len);
            self.basket = Some(basket);
        }
        self.basket
            .as_mut()
            .ok_or_else(|| crate::riofs::Error::Format("wbranch basket not initialized".into()))
    }

    /// Write the field addressed by the declaration index `path` of one
    /// struct item into this split child branch's current basket (creating
    /// it on demand), mirroring [`write`](#method.write) bookkeeping
    /// (entries, entry_number, basket offsets, basket_size overflow flush).
    /// The field bytes come from
    /// [`Marshaler::marshal_field_path`](crate::Marshaler::marshal_field_path)
    /// (Lot 7c-1 recursive split writing: `path` addresses a leaf field at
    /// arbitrary nesting depth, a single-element path `&[idx]` marshaling an
    /// unsplit nested-struct leaf or `[Inner; N]` array through the same
    /// class-buffer framing `marshal_field` would write).
    ///
    /// `split` provides the tree name and `seek_pdir` baked into the child
    /// basket keys; the basket key version is bumped for big files by
    /// `Key::new_key_for_basket_internal` itself.
    pub(crate) fn write_split_field_path<T>(
        &mut self,
        path: &[usize],
        item: &T,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32>
    where
        T: Marshaler + Sized,
    {
        let basket = self.ensure_split_basket(split, file, seek_pdir)?;
        let sz_old = basket.wbuf.len();
        let n = item.marshal_field_path(path, &mut basket.wbuf)? as i32;
        basket.update(sz_old as i64)?;
        self.finish_split_field_write(n, split, file, seek_pdir)
    }

    /// Write the `kSTLNode` element-count entry of a split `Vec<Inner>`
    /// column (Lot 7c-2): the bare big-endian `i32` element count of this
    /// entry, through the same split-child basket machinery as
    /// [`write_split_field_path`](#method.write_split_field_path).
    ///
    /// `count` is the element count the caller already marshaled for its
    /// `fMaximum` bookkeeping, so the value written and the maximum tracked
    /// come from a single source of truth.
    pub(crate) fn write_split_stl_len(
        &mut self,
        count: usize,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        let basket = self.ensure_split_basket(split, file, seek_pdir)?;
        let sz_old = basket.wbuf.len();
        let (_n_elems, written) = basket.wbuf.write_stl_vec_len(count)?;
        basket.update(sz_old as i64)?;
        self.finish_split_field_write(written as i32, split, file, seek_pdir)
    }

    /// Write one `kSTLMemberNode` column entry of a split `Vec<Inner>`
    /// column (Lot 7c-2): the values of a single element field across the
    /// WHOLE entry's vector, marshaled by
    /// [`Marshaler::marshal_vec_element_field`](crate::Marshaler::marshal_vec_element_field).
    ///
    /// A primitive or `[T; N]`-of-primitives column writes ZERO bytes when the
    /// vector is empty; a `String` column always writes its
    /// `TStreamerSTLstring` header. Either way the entry offset is recorded
    /// and the entry counters bumped, so a 0-byte entry stays readable through
    /// the basket offset table (`entry_offset_len = 1000` on every split
    /// column).
    pub(crate) fn write_split_stl_member<T>(
        &mut self,
        vec_path: &[usize],
        item: &T,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32>
    where
        T: Marshaler + Sized,
    {
        let member_idx = self.split_member_idx();
        let basket = self.ensure_split_basket(split, file, seek_pdir)?;
        let sz_old = basket.wbuf.len();
        let n = item.marshal_vec_element_field(vec_path, member_idx, &mut basket.wbuf)? as i32;
        basket.update(sz_old as i64)?;
        self.finish_split_field_write(n, split, file, seek_pdir)
    }

    /// The element-struct field index of a `kSTLMemberNode` column, read from
    /// the branch's own ROOT `fID` (Lot 7c-2): the split writer sets it to
    /// the 0-based field index of the element field inside the element
    /// struct, which is exactly the index
    /// [`Marshaler::marshal_slice_field`](crate::Marshaler::marshal_slice_field)
    /// expects.
    fn split_member_idx(&self) -> usize {
        self.branch
            .tbranch_element()
            .map(|el| el.element_id())
            .unwrap_or(0) as usize
    }

    /// Post-write bookkeeping of [`write_split_field_path`]: entry counters,
    /// the `fNevBufSize` clobber gate (`entry_offset_len == 0`, Lot 7b) and
    /// the ROOT-faithful basket overflow flush policy.
    fn finish_split_field_write(
        &mut self,
        n: i32,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        let tbranch = self.branch.tbranch_mut();
        tbranch.entries += 1;
        tbranch.entry_number += 1;

        // Basket header `fNevBufSize` (Lot 7b): for a primitive split child
        // (`entry_offset_len == 0`, no offset table) ROOT's reader strides the
        // basket payload by `fNevBufSize` (`TBasket::GetEntryPointer`,
        // `tree/tree/src/TBasket.cxx`: `offset = fKeylen + entry*fNevBufSize`),
        // so `fNevBufSize` must carry the fixed per-entry byte size — the
        // maximum entry size, exactly the pre-Lot-7b clobber (verified against
        // the ROOT 6.40.06 reference: a split `int` child basket is written
        // with `fNevBufSize = 4`). For a variable-length child
        // (`entry_offset_len > 0`: String / `Vec<T>`) ROOT keeps
        // `fNevBufSize` equal to the branch `fEntryOffsetLen` (`TBasket.cxx`
        // ctor `fNevBufSize(branch->GetEntryOffsetLen())`) and reads entries
        // through the offset table instead, so the clobber must NOT run there
        // (it would corrupt the header and let a >1000-entry basket index the
        // offset table out of bounds).
        // Basket overflow (Lot 7b, ROOT-faithful policy): flush the current
        // basket when the next entry could overflow it, exactly like ROOT's
        // `TBranch::FillImpl` (`tree/tree/src/TBranch.cxx`):
        //
        // ```text
        // nsize  = entry_offset_len ? nevbuf * 4 : 0
        // flush  = lnew + 2 * nsize + nbytes >= fBasketSize
        // ```
        //
        // where `lnew` is the buffered size after this entry (`sz_new`) and
        // `nbytes` the just-written entry (`n`). The `2 * nsize` term accounts
        // for the `nevbuf + 1` offset table written at the end of the basket
        // buffer (`TBasket::WriteBuffer`), so the offset table never spills
        // past the basket size. A single entry larger than `basket_size` is
        // NOT split mid-entry (ROOT cannot either: the basket buffer grows
        // past `fBasketSize` and the basket flushes with the next entry).
        // `nev_buf` is small (bounded by `fEntryOffsetLen` growth), so the
        // i32 -> usize conversion is exact.
        // (Basket is guaranteed present: split child writers always create it
        // via `ensure_split_basket` before reaching this bookkeeping.)
        let (nev_buf, sz_new) = match &self.basket {
            Some(b) => (b.basket.nev_buf, b.wbuf.len()),
            None => {
                return Err(crate::riofs::Error::Format(
                    "wbranch basket not initialized".into(),
                ));
            }
        };
        if self.branch.tbranch().entry_offset_len == 0 {
            let nev_size = self.basket.as_ref().map(|b| b.basket.nev_size).unwrap_or(0);
            if n > nev_size
                && let Some(b) = self.basket.as_mut()
            {
                b.basket.nev_size = n;
            }
        }
        let offset_term = 2 * (4 * nev_buf) as usize;
        if sz_new + offset_term + (n as usize) >= self.branch.tbranch().basket_size as usize {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.flush_mid_stream(file)?;
            let basket = self.create_new_basket_with_key(key, offset_len);
            self.basket = Some(basket);
        }

        Ok(n)
    }

    /// Build the basket key of the next split child basket (child branch
    /// name, tree name, `"TBasket"` class, cycle); the key version is bumped
    /// for big files by `Key::new_key_for_basket_internal` itself.
    fn split_child_basket_key(
        &self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Key {
        let cycle = self.branch.tbranch().write_basket as i16 + 1;
        crate::riofs::Key::new_key_for_basket_internal(
            self.branch.name().to_string(),
            split.tree_name.clone(),
            "TBasket".to_string(),
            cycle,
            file,
            seek_pdir,
        )
    }

    /// Flush the current basket of a split child branch at tree close: writes
    /// the basket to the file only when it holds at least one entry (a child
    /// branch whose iterator was never pulled keeps its never-flushed basket,
    /// mirroring the unsplit [`flush`](#method.flush) empty-basket skip).
    pub(crate) fn flush_split_child(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        if self
            .basket
            .as_ref()
            .map(|b| b.basket.nev_buf == 0)
            .unwrap_or(true)
        {
            trace!(";WBranch.flush_split_child.skip_empty:{:?}", true);
            return Ok(());
        }
        self.flush(file)
    }
}
