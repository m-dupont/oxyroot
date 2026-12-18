use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{MarshallerKind, RVersioner};
use crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type;
use crate::rdict::streamers::make_streamer_for_marshaler_type;
use crate::rtree::basket::Basket;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::WriterTree;
use crate::rtree::wbasket::{BasketBytesWritten, WBasket};
use crate::{Branch, Marshaler, Named, Object, RootFile, rvers};
use log::trace;
use std::fmt::Debug;

/// Type-erased iterator of marshalable items for a single branch.
///
/// The underlying iterator and item type are erased **once per branch** when the
/// branch is created (see [WBranch::new]), instead of boxing every entry into a
/// boxed trait object. [marshal_next](MarshalerIter::marshal_next) pulls the next
/// item from the iterator on the stack and marshals it directly into `w` through the
/// branch's [Leaf] (preserving the `TLeafC`/`TLeafElement` bookkeeping of
/// `Leaf::write_to_buffer`), returning the number of bytes written, or `Ok(None)`
/// when the underlying iterator is exhausted.
pub(crate) trait MarshalerIter {
    fn marshal_next(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
    ) -> crate::rbytes::Result<Option<i64>>;
}

/// Adapter erasing the item type of a typed iterator of [Marshaler] items.
///
/// The item is pulled on the stack and written through `leaf` without any
/// per-entry heap allocation.
struct TypedMarshalerIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    iter: I,
}

impl<I> MarshalerIter for TypedMarshalerIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    fn marshal_next(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
    ) -> crate::rbytes::Result<Option<i64>> {
        let Some(item) = self.iter.next() else {
            return Ok(None);
        };
        let n = leaf.write_to_buffer(w, &item)?;
        Ok(Some(n))
    }
}

pub struct WBranch<'a> {
    branch: Branch,
    iterator: Box<dyn MarshalerIter + 'a>,
    basket: Option<WBasket>,
    /// Deferred `rdict` error captured at branch creation when the
    /// `TStreamerInfo` builder rejects the branch type's `Marshaler`
    /// metadata (unsupported field type, array length overflow, ...).
    /// `WriterTree::new_branch` keeps its infallible `-> ()` signature, so
    /// the error surfaces on the first `write` / `flush` instead of
    /// panicking at construction time.
    init_error: Option<crate::rdict::Error>,
}

impl WBranch<'_> {
    pub fn branch(&self) -> &Branch {
        &self.branch
    }
}

impl Debug for WBranch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let b = self.basket.as_ref().map(|b| &b.basket);
        f.debug_struct("WBranch")
            .field("branch", &self.branch)
            .field("wbasket", &b)
            .finish()
    }
}

impl<'a> WBranch<'a> {
    pub(crate) fn new<U>(
        name: &str,
        it: impl Iterator<Item = U> + 'a,
        tree: &mut WriterTree<'a>,
    ) -> Self
    where
        U: Marshaler + 'a,
    {
        Self::new_with_basket_size(name, it, tree, tree.basket_size())
    }

    /// Create a branch with an explicit basket size (in bytes), overriding the
    /// tree's default basket size for this branch only. Values below ROOT
    /// 6.32.24's minimum ([`MIN_BASKET_SIZE`](crate::rtree::branch::tbranch::MIN_BASKET_SIZE))
    /// are clamped up via [`clamp_basket_size`].
    pub(crate) fn new_with_basket_size<U>(
        name: &str,
        it: impl Iterator<Item = U> + 'a,
        tree: &mut WriterTree<'a>,
        basket_size: i32,
    ) -> Self
    where
        U: Marshaler + 'a,
    {
        trace!(";WBranch.new.name:{:?}", name);
        trace!(";WBranch.new.code:{:?}", U::root_code());

        let mut tbanch = TBranch::new(name.to_string());

        tbanch.iobits = tree.iobits();
        // branch.compress = f.compression();
        tbanch.basket_size = clamp_basket_size(basket_size);
        tbanch.max_baskets = DEFAULT_MAX_BASKETS;
        tbanch.basket_entry.push(0);

        tbanch.named.title = format!("{}/{}", name, U::root_code());

        let leaf = Leaf::new::<U>(&tbanch);
        trace!("WBranch.new.leaf:{:?}", leaf);
        trace!(";WBranch.new.title:{:?}", tbanch.named.title);

        let mut init_error: Option<crate::rdict::Error> = None;

        let branch = match U::kind() {
            MarshallerKind::Primitive => Branch::Base(tbanch),

            MarshallerKind::Slice { .. } => {
                tbanch.entry_offset_len = 1000;
                let class_name = U::class_name();
                trace!(";WBranch.new.class_name:{:?}", U::class_name());
                match make_streamer_for_marshaler_type::<U>() {
                    Ok(streamer) => {
                        tree.add_streamer(streamer);
                        let branch = TBranchElement::new(class_name, tbanch);
                        Branch::Element(branch)
                    }
                    Err(e) => {
                        // Defer the error to write/flush: keep an infallible
                        // `new_branch` signature with a placeholder branch.
                        init_error = Some(e);
                        Branch::Base(tbanch)
                    }
                }
            }
            MarshallerKind::String => {
                tbanch.entry_offset_len = 1000;
                Branch::Base(tbanch)
            }
            MarshallerKind::Struct { .. } => {
                tbanch.entry_offset_len = 1000;
                let class_name = U::class_name();
                trace!(";WBranch.new.struct.class_name:{:?}", class_name);
                // Lot 6a: a struct type may carry nested struct fields; the
                // tree needs one `TStreamerInfo` per struct level (root +
                // every nested level, deduplicated by class name in
                // first-encounter depth-first order). The root record is
                // the one the branch carries its class metadata from.
                match make_all_streamer_infos_for_marshaler_type::<U>() {
                    Ok(all) => {
                        let streamer = all[0].clone();
                        for si in &all {
                            tree.add_streamer(si.clone());
                        }

                        // ROOT writes the branch class checksum and class
                        // version on the branch itself
                        // (`TBranchElement::SetObject`,
                        // `tree/tree/src/TBranchElement.cxx`): an unsplit
                        // struct branch carries the `TStreamerInfo`
                        // checksum/class version so ROOT can verify the
                        // branch against the streamer info when reading the
                        // file back.
                        let (chksum, clsver) = (streamer.chksum(), streamer.clsver());
                        let mut branch = TBranchElement::new(class_name, tbanch);
                        branch.set_class_metadata(chksum, clsver as i16);

                        Branch::Element(branch)
                    }
                    Err(e) => {
                        // Defer the error to write/flush (see the Slice arm).
                        init_error = Some(e);
                        Branch::Base(tbanch)
                    }
                }
            }
            MarshallerKind::Array { .. } => Branch::Base(tbanch),
        };

        trace!(";WBranch.new.rust_type_to_kind:{:?}", U::kind());

        let mut branch = Self {
            branch,
            iterator: Box::new(TypedMarshalerIter { iter: it }),
            basket: None,
            init_error,
        };
        // branch.basket = Some(branch.create_new_basket(tree, None));
        branch.branch.tbranch_mut().leaves.push(leaf);
        trace!("WBranch.new.branch:{:?}", branch);
        branch
    }

    pub fn write(
        &mut self,
        tree: &WriterTree<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<Option<i32>> {
        // Surface a deferred streamer-builder error captured at branch
        // creation (see `init_error`): `WriterTree::write` maps it to
        // `crate::Error::Format`.
        if let Some(err) = self.init_error.take() {
            return Err(crate::riofs::Error::Rdict(err));
        }
        // trace!(";WBranch.write.call:{:?}", true);
        let basket = match &mut self.basket {
            None => {
                self.basket = Some(self.create_new_basket(tree, file, seek_pdir));
                self.basket.as_mut().unwrap() // safe because we juste created it
            }
            Some(b) => b,
        };

        let ident = format!("{}.a{}", self.branch.name(), self.branch.tbranch().entries);
        let tbranch = self.branch.tbranch_mut();

        // Pull the next item through the leaf first (it may return None). The
        // basket offset bookkeeping then uses the buffer size captured right
        // before the item bytes were written; `n` is the byte delta reported by
        // the leaf, identical to sz_new - sz_old.
        assert_eq!(tbranch.leaves.len(), 1);
        let sz_old = basket.wbuf.len();
        let ret = match self
            .iterator
            .marshal_next(&mut basket.wbuf, &mut tbranch.leaves[0])?
        {
            Some(n) => {
                // trace!(";WBranch.write.{ident}.item:{:?}", n);
                // self.branch.write(item);
                tbranch.entries += 1;
                tbranch.entry_number += 1;

                basket.update(sz_old as i64)?;

                let n = n as i32;
                if n > basket.basket.nev_size {
                    basket.basket.nev_size = n;
                }

                let sz_new = basket.wbuf.len();
                trace!(";WBranch.write.{ident}.sz_new:{:?}", sz_new);

                if sz_new + n as usize >= tbranch.basket_size as usize {
                    self.flush(file)?;
                    self.basket = Some(self.create_new_basket(tree, file, seek_pdir));
                }

                Some(n)
            }
            None => None,
        };
        Ok(ret)
    }

    fn create_new_basket(
        &mut self,
        tree: &WriterTree<'_>,
        f: &RootFile,
        seek_pdir: i64,
    ) -> WBasket {
        trace!(";WBranch.create_new_basket.call:{:?}", true);
        trace!(
            ";WBranch.create_new_basket.b.write_basket:{:?}",
            self.branch.tbranch_mut().write_basket
        );
        let cycle = self.branch.tbranch_mut().write_basket as i16 + 1;
        let basket_size = self.branch.tbranch_mut().basket_size;
        let offset_len = self.branch.tbranch_mut().entry_offset_len;
        let basket = Basket::new_from_branch(
            &self.branch,
            cycle,
            basket_size,
            offset_len,
            tree,
            f,
            seek_pdir,
        );
        trace!(";WBranch.create_new_basket.basket:{:?}", basket);
        let n = self.branch.tbranch_mut().write_basket;
        if n > self.branch.tbranch_mut().max_baskets {
            self.branch.tbranch_mut().max_baskets = n;
        }
        trace!(
            ";WBranch.create_new_basket.b.max_baskets:{:?}",
            self.branch.tbranch_mut().max_baskets
        );
        WBasket::new(basket)
    }

    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        // Surface a deferred streamer-builder error captured at branch
        // creation (see `init_error`), same as in `write`.
        if let Some(err) = self.init_error.take() {
            return Err(crate::riofs::Error::Rdict(err));
        }
        trace!(";WBranch.flush.call:{:?}", true);
        let basket = self.basket.as_mut().unwrap();

        // Skip a spurious empty trailing basket: when the final entry of the
        // iterator triggers the mid-write flush in `WBranch::write`, a fresh
        // empty `WBasket` is allocated and the iterator is then exhausted
        // before anything is buffered in it. Writing it would append a basket
        // with 0 entries (and, for `Slice`/`String` branches whose `offsets`
        // are pre-sized to `entry_offset_len`, a bogus `nev_buf + 1` offset
        // table). ROOT's own writer never persists such a basket, so skip it.
        // The `write_basket > 0` condition keeps a branch with zero entries
        // (whose only basket has never been flushed) behaving exactly as
        // before.
        if basket.basket.nev_buf == 0 && self.branch.tbranch().write_basket > 0 {
            trace!(";WBranch.flush.skip_empty_trailing_basket:{:?}", true);
            return Ok(());
        }

        let b = basket.write_to_file(file)?;
        trace!(";WBranch.flush.basket_bytes_writter:{:?}", b);
        let BasketBytesWritten {
            tot_bytes,
            zip_bytes,
        } = b;
        self.branch.tbranch_mut().tot_bytes += tot_bytes;
        self.branch.tbranch_mut().zip_bytes += zip_bytes;

        self.branch
            .tbranch_mut()
            .basket_bytes
            .push(basket.basket.key().n_bytes());

        let n = self.branch.tbranch_mut().entries();
        self.branch.tbranch_mut().basket_entry.push(n);
        self.branch
            .tbranch_mut()
            .basket_seek
            .push(basket.basket.key().seek_key());

        trace!(
            ";WBranch.flush.basket_bytes:{:?}",
            self.branch.tbranch_mut().basket_bytes
        );

        trace!(
            ";WBranch.flush.basket_entry:{:?}",
            self.branch.tbranch_mut().basket_entry
        );

        trace!(
            ";WBranch.flush.basket_seek:{:?}",
            self.branch.tbranch_mut().basket_seek
        );

        self.branch.tbranch_mut().write_basket += 1;
        Ok(())
    }
}

impl Marshaler for WBranch<'_> {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let _len = w.len().saturating_sub(1);
        trace!(";WBranch.marshal.buf.pos:{:?}", w.pos());
        match &self.branch {
            Branch::Base(tb) => tb.marshal(w),
            Branch::Element(te) => te.marshal(w),
        }

        // todo!()
    }
}

impl Object for WBranch<'_> {
    fn class(&self) -> &'_ str {
        self.branch.class()
    }
}

impl Named for WBranch<'_> {
    fn name(&self) -> &'_ str {
        self.branch.name()
    }
}

impl RVersioner for WBranch<'_> {
    fn rversion(&self) -> i16 {
        rvers::BRANCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtree::branch::tbranch::TBranch;

    fn make_string_leaf() -> Leaf {
        let mut b = TBranch::new("s".to_string());
        b.named.name = "s".to_string();
        Leaf::new::<String>(&b)
    }

    /// `TypedMarshalerIter` must pull items from the underlying iterator, marshal
    /// them directly into the `WBuffer` through the leaf, and return `Ok(None)`
    /// upon exhaustion, writing exactly the bytes `Leaf::write_to_buffer` would
    /// have written for the same values.
    #[test]
    fn typed_marshaler_iter_marshals_items_until_exhaustion() {
        let values: Vec<String> = vec![
            String::new(),
            "a".to_string(),
            "hello world".to_string(),
            "some longer string value for the leaf bookkeeping".to_string(),
        ];

        // reference: per-value byte sizes produced by the leaf path
        // (Leaf::write_to_buffer), computed one value at a time.
        let mut expected_sizes = Vec::new();
        for v in values.iter() {
            let mut ref_leaf = make_string_leaf();
            let mut expected = WBuffer::new(0);
            let n = ref_leaf.write_to_buffer(&mut expected, v).unwrap();
            assert_eq!(
                expected.p().len() as i64,
                n,
                "leaf byte count must match bytes written"
            );
            expected_sizes.push(n as usize);
        }

        // the iterator path shares one leaf across values (as WBranch::write does)
        let mut iter = TypedMarshalerIter {
            iter: values.iter().cloned(),
        };
        let mut leaf = make_string_leaf();
        let mut w = WBuffer::new(0);
        let mut count = 0;
        let mut sizes = Vec::new();
        while let Some(n) = iter.marshal_next(&mut w, &mut leaf).unwrap() {
            count += 1;
            sizes.push(n as usize);
        }

        assert_eq!(count, values.len(), "one item per input value");
        assert_eq!(
            w.p().len(),
            sizes.iter().sum::<usize>(),
            "total bytes written equals sum of per-item counts"
        );
        assert_eq!(
            sizes, expected_sizes,
            "per-item byte counts returned by marshal_next"
        );
    }

    /// The leaf must receive the items in order and its `TLeafC` bookkeeping
    /// (max / tleaf.len updates of `LeafC::write_to_buffer`) must be exercised
    /// through the shared-leaf path without errors.
    #[test]
    fn typed_marshaler_iter_updates_leaf_bookkeeping() {
        let values: Vec<String> = vec!["ab".to_string(), "abc".to_string(), "ab".to_string()];
        let mut iter = TypedMarshalerIter {
            iter: values.iter().cloned(),
        };
        let mut leaf = make_string_leaf();

        let mut w = WBuffer::new(0);
        let mut total = 0i64;
        while let Some(n) = iter.marshal_next(&mut w, &mut leaf).unwrap() {
            total += n;
        }
        assert_eq!(total as usize, w.p().len(), "sum of returned sizes");

        match &leaf {
            Leaf::C(_) => {
                // TLeafC string leaf: etype is the size of the Rust String
                // struct; the shared-leaf write path must have updated the
                // leaf bookkeeping without errors (checked via write results).
                assert_eq!(leaf.etype(), std::mem::size_of::<String>() as i32);
            }
            _ => panic!("expected a Leaf::C for String values"),
        }
    }

    /// An exhausted iterator must keep returning `Ok(None)`.
    #[test]
    fn typed_marshaler_iter_exhaustion_is_stable() {
        let mut iter = TypedMarshalerIter {
            iter: [1i32].iter().copied(),
        };
        let mut leaf = Leaf::new::<i32>(&TBranch::new("i".to_string()));
        let mut w = WBuffer::new(0);

        assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_some());
        assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_none());
        assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_none());
    }

    /// A manual `Marshaler` struct whose `StructField` metadata is invalid
    /// (unknown `root_type`) must NOT panic in `WriterTree::new_branch`
    /// (which keeps its infallible `-> ()` signature): the `rdict::Error`
    /// is deferred to `WBranch::write` and surfaces as
    /// `Err(crate::Error::Format(_))` from `WriterTree::write`.
    #[test]
    fn new_branch_with_invalid_struct_field_defers_error_to_write() {
        use crate::rbytes::{MarshallerKind, StructField};
        use crate::rtree::tree::WriterTree;

        // A minimal manual struct Marshaler carrying one field with an
        // unsupported root_type ("Complex128"): the streamer builder rejects
        // it with `rdict::Error::Unsupported`.
        struct BadStruct;
        impl Marshaler for BadStruct {
            fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
                unimplemented!("never marshalled: the branch errors before writing")
            }
            fn kind() -> MarshallerKind {
                MarshallerKind::Struct {
                    fields: vec![StructField {
                        name: "c",
                        root_type: "Complex128",
                        array_len: None,
                        vec: None,
                        nested: None,
                    }],
                }
            }
            fn root_code() -> String {
                "BadStruct".to_string()
            }
            fn class_name() -> String {
                "BadStruct".to_string()
            }
        }

        let mut tree = WriterTree::new("badtree");
        // Must not panic despite the invalid streamer metadata.
        tree.new_branch("bad", [BadStruct]);

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_bad_struct_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let err = tree.write(&mut file).unwrap_err();
        let _ = std::fs::remove_file(&path);

        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
        assert!(
            err.to_string().contains("Complex128"),
            "error must report the unsupported field type, got `{err}`"
        );
    }
}
