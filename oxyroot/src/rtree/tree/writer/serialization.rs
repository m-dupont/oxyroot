use super::WriterTree;
use crate::rbytes::wbuffer::RefKey;
use crate::rbytes::{RVersioner, WBuffer};
use crate::rcont::objarray::WriterObjArray;
use crate::rtree::branch::wbranch::WBranchOrSplit;
use crate::{Marshaler, Named, Object, rvers};
use log::trace;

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
