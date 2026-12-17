use crate::rbytes::wbuffer::RefKey;
use crate::rbytes::{RVersioner, WBuffer};
use crate::rcont::objarray::WriterObjArray;
use crate::rdict::StreamerInfo;
use crate::riofs::file::RootFileStreamerInfoContext;
#[cfg(test)]
use crate::rtree::branch::MIN_BASKET_SIZE;
use crate::rtree::branch::wbranch::WBranch;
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
    tree: Tree<WBranch<'a>>,
    callbacks: Vec<Box<dyn FnMut(StateCallBack) + 'a>>,
    /// Default basket size (in bytes) assigned to newly created branches.
    basket_size: i32,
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

    /// Add a new branch to the tree.
    ///
    /// Accepts any [`IntoIterator`] (collections such as `Vec<T>`, arrays `[T; N]`,
    /// ranges `0..10`, or iterators borrowing local data). At this point, the
    /// iterator is not consumed; it is pulled lazily when calling [`WriterTree::write`].
    /// The `T` type must implement [Marshaler](crate::Marshaler).
    ///
    /// In order to write a custom struct across multiple branches, derive
    /// [`WriteToTree`](crate::WriteToTree).
    pub fn new_branch<T, S>(&mut self, name: S, provider: impl IntoIterator<Item = T, IntoIter: 'a>)
    where
        T: Marshaler + 'a,
        S: AsRef<str>,
    {
        let wbranchwb = WBranch::new::<T>(name.as_ref(), provider.into_iter(), self);
        self.tree.branches.push(wbranchwb);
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
        self.tree.branches.push(wbranchwb);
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
                for f in self.callbacks.iter_mut() {
                    f(StateCallBack::Branch(b.name().to_string()));
                }
                match b.write(self, file, seek_pdir)? {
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

    fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        trace!(";WriterTree.flush:{:?}", true);
        for b in self.tree.branches.iter_mut() {
            b.flush(file)?;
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
            let mut branches = WriterObjArray::new();
            // let tbranches = std::mem::take()
            for b in self.tree.branches.iter() {
                branches.push(b, RefKey::Ptr(std::ptr::addr_of!(*b) as usize));
            }
            w.write_object(&branches)?;
        }

        trace!(";WriterTree.marshal.buf.value:{:?}", &w.p()[len..]);
        {
            let mut leaves = WriterObjArray::new();
            for b in self.tree.branches.iter() {
                for leaf in b.branch().tbranch().leaves.iter() {
                    leaves.push(leaf, RefKey::Ptr(std::ptr::addr_of!(*leaf) as usize));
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
}
