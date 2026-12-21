mod tbranch;
pub(crate) mod tbranch_element;
mod tbranch_props;

pub(crate) mod wbranch;

#[cfg(test)]
pub(crate) use crate::rtree::branch::tbranch::MIN_BASKET_SIZE;
pub(crate) use crate::rtree::branch::tbranch::TBranch;
pub(crate) use crate::rtree::branch::tbranch::{DEFAULT_BASKET_SIZE, clamp_basket_size};
pub(crate) use crate::rtree::branch::tbranch_element::TBranchElement;
use std::fmt::Debug;

use crate::rbytes::UnmarshalerInto;
use crate::rbytes::rbuffer::RBuffer;
use crate::riofs::file::{RootFileReader, RootFileStreamerInfoContext};
use crate::root::traits::{Named, Object};

use crate::rtree::streamer_type::type_name_cpp_to_rust;
use crate::rtypes::FactoryItemRead;
use log::trace;
use std::marker::PhantomData;

pub(crate) enum BranchChunks {
    RegularSized((i32, i32, Vec<u8>)),
    IrregularSized((i32, Vec<Vec<u8>>, i32)), // _,_, header_bytes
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
                    crate::rbytes::Error::Misc(
                        "failed to downcast TBranch factory object".to_string(),
                    )
                }),
            "TBranchElement" => obj
                .downcast::<TBranchElement>()
                .map(|b| Branch::Element(*b))
                .map_err(|_| {
                    crate::rbytes::Error::Misc(
                        "failed to downcast TBranchElement factory object".to_string(),
                    )
                }),
            other => Err(crate::rbytes::Error::Misc(format!(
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
            Box::new(self.try_get_baskets_buffer().flat_map(move |chunk_res| {
                let chunk = match chunk_res {
                    Ok(c) => c,
                    Err(e) => return vec![Err(e)],
                };
                match chunk {
                    BranchChunks::RegularSized((n, _chunk_size, buf)) => {
                        let mut r = RBuffer::new(&buf, 0);
                        let cap = n.max(0) as usize;
                        let mut v = Vec::with_capacity(cap);

                        for _i in 0..n {
                            match func(&mut r) {
                                Ok(item) => v.push(Ok(item)),
                                Err(e) => {
                                    // Stop decoding this chunk on the first error so a
                                    // misaligned cursor does not keep reading garbage.
                                    v.push(Err(e));
                                    break;
                                }
                            }
                        }
                        v
                    }
                    BranchChunks::IrregularSized((_n, data_chuncked, header_bytes)) => {
                        trace!(
                            ";Branch.try_get_baskets.unzip.IrregularSized.start.header_bytes:{:?}",
                            header_bytes
                        );

                        data_chuncked
                            .iter()
                            .map(|buf| {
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

                        data_chuncked
                            .iter()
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
    /// Checks type compatibility upfront (returning [`Error::TypeMismatch`](crate::error::Error::TypeMismatch)
    /// if incompatible) and yields `crate::Result<T>` for each entry so basket I/O,
    /// decompression, or unmarshaling errors are returned instead of panicking.
    pub fn try_as_iter<'a, T>(
        &'a self,
    ) -> crate::Result<impl Iterator<Item = crate::Result<T>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        let ok_typename = match T::classe_name() {
            None => true,
            Some(tys) => tys.contains(&self.item_type_name()),
        };

        if !ok_typename {
            // `T::classe_name()` returned Some here (ok_typename is false
            // only when it did); unwrap_or_default keeps this unwrap-free.
            let given = T::classe_name().unwrap_or_default();
            Err(crate::error::Error::TypeMismatch {
                given: format!("one of {:?}", given),
                expected: self.item_type_name(),
            })
        } else {
            Ok(self.try_get_basket(|r| r.read_object_into::<T>().map_err(Into::into)))
        }
    }

    /// Create a fallible iterator over the data of a column (`TBranch`) without
    /// checking whether `T` matches the column's C++ type.
    ///
    /// Basket I/O, decompression, and unmarshaling errors are yielded as `Err(...)`
    /// instead of panicking.
    pub fn try_as_iter_unchecked<'a, T>(&'a self) -> impl Iterator<Item = crate::Result<T>> + 'a
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.try_get_basket(|r| r.read_object_into::<T>().map_err(Into::into))
    }

    /// Create an iterator over the data of a column (`TBranch`).
    ///
    /// # Panics
    ///
    /// Panics if reading, decompressing, or unmarshaling an entry fails during iteration
    /// (for example on a corrupted basket or missing file reader). Use
    /// [`Branch::try_as_iter`] for fallible iteration.
    pub fn as_iter<'a, T>(&'a self) -> crate::Result<impl Iterator<Item = T> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        Ok(self.try_as_iter::<T>()?.map(|res| {
            res.expect(
                "failed to decode branch entry; use Branch::try_as_iter for fallible iteration",
            )
        }))
    }

    /// Create an iterator over the data of a column (`TBranch`) but will not check if the provided `T` is
    /// compatible with actual C++ type of the column.
    ///
    /// # Panics
    ///
    /// Panics if reading, decompressing, or unmarshaling an entry fails during iteration
    /// (for example on a type mismatch, corrupted basket, or missing file reader). Use
    /// [`Branch::try_as_iter_unchecked`] for fallible iteration.
    pub fn as_iter_unchecked<'a, T>(&'a self) -> impl Iterator<Item = T> + 'a
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.try_as_iter_unchecked::<T>().map(|res| {
            res.expect("failed to decode branch entry; use Branch::try_as_iter_unchecked for fallible iteration")
        })
    }

    pub(crate) fn _streamer_type(&self) -> Option<i32> {
        match self {
            Branch::Base(_bb) => None,
            Branch::Element(be) => Some(be.streamer_type()),
        }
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
mod tests {
    use super::{Branch, FactoryItemRead, TBranch};
    use crate::error::Error;
    use crate::{RootFile, WriterTree};
    use std::path::PathBuf;

    fn temp_root_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "oxyroot_branch_try_iter_{tag}_{}.root",
            std::process::id()
        ))
    }

    #[test]
    fn try_from_non_branch_factory_object_returns_error() {
        // a factory object that is neither TBranch nor TBranchElement (here
        // a TNamed) must convert to Err(rbytes::Error::Misc(_)) naming the
        // unexpected class instead of panicking.
        let named: Box<dyn FactoryItemRead> = Box::new(crate::rbase::Named::default());
        let err = Branch::try_from(named).unwrap_err();
        match err {
            crate::rbytes::Error::Misc(msg) => {
                assert!(
                    msg.contains("TNamed"),
                    "error must mention the unexpected class `TNamed`, got: {msg}"
                );
                assert!(
                    msg.contains("unsupported branch class"),
                    "error must describe the unsupported class, got: {msg}"
                );
            }
            other => panic!("expected rbytes::Error::Misc, got: {other:?}"),
        }
    }

    #[test]
    fn try_as_iter_parity_regular_and_irregular_branches() {
        let path = temp_root_path("parity");
        let _ = std::fs::remove_file(&path);

        let expected_ints = vec![-10_i32, 0, 42, 12345];
        let expected_strs = vec![
            "".to_string(),
            "hello".to_string(),
            "world".to_string(),
            "oxyroot fallible iter".to_string(),
        ];

        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("t");
            tree.new_branch("nums", expected_ints.clone());
            tree.new_branch("strs", expected_strs.clone());
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish file");
        }

        {
            let mut file = RootFile::open(&path).expect("reopen temp RootFile");
            let tree = file.get_tree("t").expect("get tree");

            let nums = tree.branch("nums").expect("nums branch");
            let from_as_iter: Vec<i32> = nums.as_iter::<i32>().expect("as_iter i32").collect();
            let from_try_iter: Vec<i32> = nums
                .try_as_iter::<i32>()
                .expect("try_as_iter i32")
                .collect::<crate::Result<Vec<_>>>()
                .expect("all i32 entries ok");
            let from_try_unchecked: Vec<i32> = nums
                .try_as_iter_unchecked::<i32>()
                .collect::<crate::Result<Vec<_>>>()
                .expect("all unchecked i32 entries ok");
            assert_eq!(from_try_iter, from_as_iter);
            assert_eq!(from_try_unchecked, from_as_iter);
            assert_eq!(from_try_iter, expected_ints);

            let strs = tree.branch("strs").expect("strs branch");
            let s_as_iter: Vec<String> =
                strs.as_iter::<String>().expect("as_iter String").collect();
            let s_try_iter: Vec<String> = strs
                .try_as_iter::<String>()
                .expect("try_as_iter String")
                .collect::<crate::Result<Vec<_>>>()
                .expect("all String entries ok");
            let s_try_unchecked: Vec<String> = strs
                .try_as_iter_unchecked::<String>()
                .collect::<crate::Result<Vec<_>>>()
                .expect("all unchecked String entries ok");
            assert_eq!(s_try_iter, s_as_iter);
            assert_eq!(s_try_unchecked, s_as_iter);
            assert_eq!(s_try_iter, expected_strs);
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn try_as_iter_type_mismatch_returns_error() {
        let path = temp_root_path("mismatch");
        let _ = std::fs::remove_file(&path);

        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("t");
            tree.new_branch("nums", vec![1_i32, 2, 3]);
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish file");
        }

        {
            let mut file = RootFile::open(&path).expect("reopen temp RootFile");
            let tree = file.get_tree("t").expect("get tree");
            let nums = tree.branch("nums").expect("nums branch");

            let err = match nums.try_as_iter::<f64>() {
                Ok(_) => panic!("expected TypeMismatch error"),
                Err(e) => e,
            };
            assert!(
                matches!(err, Error::TypeMismatch { .. }),
                "expected Error::TypeMismatch, got: {err:?}"
            );
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn try_as_iter_unchecked_decode_error_returns_err_instead_of_panic() {
        let path = temp_root_path("decode_err");
        let _ = std::fs::remove_file(&path);

        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("t");
            tree.new_branch("nums", vec![1_i32]);
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish file");
        }

        {
            let mut file = RootFile::open(&path).expect("reopen temp RootFile");
            let tree = file.get_tree("t").expect("get tree");
            let nums = tree.branch("nums").expect("nums branch");

            // 4-byte i32 payload decoded as 8-byte f64 triggers an EOF error.
            let results: Vec<crate::Result<f64>> = nums.try_as_iter_unchecked::<f64>().collect();
            assert_eq!(results.len(), 1);
            assert!(
                results[0].is_err(),
                "expected Err on short buffer decode, got: {:?}",
                results[0]
            );
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn try_as_iter_missing_reader_returns_err_instead_of_panic() {
        let branch = Branch::Base(TBranch::new("no_reader".to_string()));
        let results: Vec<crate::Result<i32>> = branch.try_as_iter_unchecked::<i32>().collect();
        assert_eq!(results.len(), 1);
        assert!(
            matches!(results[0], Err(Error::Format(_))),
            "expected Err(Error::Format(_)) for missing reader, got: {:?}",
            results[0]
        );
    }

    #[test]
    fn try_get_baskets_buffer_corrupt_basket_yields_err_instead_of_truncating() {
        let path = temp_root_path("corrupt_basket");
        let _ = std::fs::remove_file(&path);

        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("t");
            tree.new_branch("nums", vec![1_i32, 2, 3]);
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish file");
        }

        {
            let mut file = RootFile::open(&path).expect("reopen temp RootFile");
            let tree = file.get_tree("t").expect("get tree");
            let mut nums = tree.branch("nums").expect("nums branch").clone();
            // Point the basket seek far past EOF so read_at fails.
            nums.tbranch_mut().basket_seek = vec![u32::MAX as i64];

            let fallible: Vec<crate::Result<_>> = nums.try_get_baskets_buffer().collect();
            assert_eq!(fallible.len(), 1);
            assert!(
                fallible[0].is_err(),
                "expected Err from try_get_baskets_buffer on corrupt seek, got ok"
            );

            // Non-fallible get_baskets_buffer preserves its silent truncate behavior.
            let legacy: Vec<_> = nums.get_baskets_buffer().collect();
            assert!(legacy.is_empty());
        }

        let _ = std::fs::remove_file(&path);
    }
}
