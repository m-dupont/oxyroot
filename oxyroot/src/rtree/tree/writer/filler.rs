use std::fmt;
use std::marker::PhantomData;

use super::{RowWriteCtx, WriterTree};
use crate::riofs::file::split_object_path;
use crate::rtree::tree::traits::WriteToTree;
use crate::{Marshaler, Named, RootFile};

/// Shared low-level state behind [`TreeFiller`] and [`DynamicTreeFiller`].
struct PushTreeState<'f> {
    file: &'f mut RootFile,
    tree: WriterTree<'static>,
    dir_path: Vec<String>,
    seek_pdir: i64,
    auto_save_bytes: Option<i64>,
    bytes_since_save: i64,
}

impl<'f> PushTreeState<'f> {
    fn new_in_dir(file: &'f mut RootFile, path: &str, basket_size: Option<i32>) -> crate::Result<Self> {
        let (dir_path, leaf_name) = split_object_path(path)?;
        let seek_pdir = file.ensure_dir_path(&dir_path)?;
        let mut tree = WriterTree::new(leaf_name);
        if let Some(size) = basket_size {
            tree.set_basket_size(size);
        }
        Ok(Self {
            file,
            tree,
            dir_path,
            seek_pdir,
            auto_save_bytes: None,
            bytes_since_save: 0,
        })
    }

    fn set_auto_save_bytes(&mut self, bytes: i64) {
        self.auto_save_bytes = (bytes > 0).then_some(bytes);
    }

    fn entries(&self) -> i64 {
        self.tree.tree.entries
    }

    fn maybe_auto_save(&mut self) -> crate::Result<()> {
        if let Some(limit) = self.auto_save_bytes
            && self.bytes_since_save >= limit
        {
            self.flush_and_checkpoint(false)?;
        }
        Ok(())
    }

    fn flush_and_checkpoint(&mut self, take_sinfos: bool) -> crate::Result<()> {
        self.tree.flush(self.file)?;
        let name = self.tree.tree.named.name().to_string();
        self.file
            .put_object_in_dir(&self.dir_path, &name, &self.tree)?;
        if take_sinfos {
            if let Some(sis) = self.tree.tree.sinfos.take() {
                for si in sis.list().iter() {
                    self.file.add_streamer_info(si.clone());
                }
            }
        } else if let Some(sis) = self.tree.tree.sinfos.as_ref() {
            for si in sis.list().iter() {
                self.file.add_streamer_info(si.clone());
            }
        }
        self.bytes_since_save = 0;
        Ok(())
    }
}

/// Typed streaming push writer for a `TTree` whose rows implement [`WriteToTree`].
///
/// Unlike [`WriterTree`], which pulls values from pre-built iterators,
/// `TreeFiller` accepts rows one by one ([`fill`](Self::fill)) or in slices
/// ([`fill_batch`](Self::fill_batch)) with zero `Rc<RefCell>` overhead, and
/// supports incremental checkpoints via [`auto_save`](Self::auto_save) or
/// [`with_auto_save_bytes`](Self::with_auto_save_bytes).
///
/// Call [`finish`](Self::finish) to flush remaining baskets and write the
/// final `TTree` header to the file. No I/O is performed on `Drop`.
#[must_use = "call finish() to write the final TTree header to the file"]
pub struct TreeFiller<'f, R> {
    state: PushTreeState<'f>,
    layout: Vec<usize>,
    _marker: PhantomData<fn(&R)>,
}

impl<'f, R: WriteToTree + 'static> TreeFiller<'f, R> {
    /// Create a new `TreeFiller` writing a top-level `TTree` named `name`.
    pub fn new(file: &'f mut RootFile, name: &str) -> crate::Result<Self> {
        Self::build(file, name, None)
    }

    /// Create a new `TreeFiller` at a hierarchical path (e.g. `"sim/hits/events"`),
    /// creating any missing parent directories.
    pub fn new_at(file: &'f mut RootFile, path: &str) -> crate::Result<Self> {
        Self::build(file, path, None)
    }

    /// Create a new `TreeFiller` with an explicit basket size (in bytes,
    /// clamped to ROOT's 100-byte minimum).
    pub fn new_with_basket_size(
        file: &'f mut RootFile,
        name: &str,
        basket_size: i32,
    ) -> crate::Result<Self> {
        Self::build(file, name, Some(basket_size))
    }

    fn build(
        file: &'f mut RootFile,
        path: &str,
        basket_size: Option<i32>,
    ) -> crate::Result<Self> {
        let mut state = PushTreeState::new_in_dir(file, path, basket_size)?;
        let mut layout = Vec::new();
        R::register_row_branches(&mut state.tree, None, &mut layout)?;
        Ok(Self {
            state,
            layout,
            _marker: PhantomData,
        })
    }

    /// Automatically call [`auto_save`](Self::auto_save) whenever at least
    /// `bytes` uncompressed bytes have been written since the last checkpoint.
    /// Values `<= 0` disable automatic checkpointing.
    pub fn with_auto_save_bytes(mut self, bytes: i64) -> Self {
        self.state.set_auto_save_bytes(bytes);
        self
    }

    /// Number of rows filled so far.
    pub fn entries(&self) -> i64 {
        self.state.entries()
    }

    /// Append a single row to the tree.
    #[inline]
    pub fn fill(&mut self, row: &R) -> crate::Result<()> {
        let written = {
            let tree_name = self.state.tree.tree.named.name();
            let branches = &mut self.state.tree.tree.branches;
            let mut ctx = RowWriteCtx {
                tree_name,
                branches,
                file: self.state.file,
                seek_pdir: self.state.seek_pdir,
                tot_bytes: 0,
                entries: 0,
            };
            let mut cursor = 0;
            R::write_row(row, &self.layout, &mut cursor, &mut ctx)?;
            ctx.tot_bytes
        };
        self.state.tree.tree.entries += 1;
        self.state.tree.tree.tot_bytes += written;
        self.state.bytes_since_save += written;
        self.state.maybe_auto_save()
    }

    /// Append a slice of rows, reusing a single [`RowWriteCtx`] across the batch.
    pub fn fill_batch(&mut self, rows: &[R]) -> crate::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if let Some(limit) = self.state.auto_save_bytes {
            for row in rows {
                let written = {
                    let tree_name = self.state.tree.tree.named.name();
                    let branches = &mut self.state.tree.tree.branches;
                    let mut ctx = RowWriteCtx {
                        tree_name,
                        branches,
                        file: self.state.file,
                        seek_pdir: self.state.seek_pdir,
                        tot_bytes: 0,
                        entries: 0,
                    };
                    let mut cursor = 0;
                    R::write_row(row, &self.layout, &mut cursor, &mut ctx)?;
                    ctx.tot_bytes
                };
                self.state.tree.tree.entries += 1;
                self.state.tree.tree.tot_bytes += written;
                self.state.bytes_since_save += written;
                if self.state.bytes_since_save >= limit {
                    self.state.flush_and_checkpoint(false)?;
                }
            }
            return Ok(());
        }

        let written = {
            let tree_name = self.state.tree.tree.named.name();
            let branches = &mut self.state.tree.tree.branches;
            let mut ctx = RowWriteCtx {
                tree_name,
                branches,
                file: self.state.file,
                seek_pdir: self.state.seek_pdir,
                tot_bytes: 0,
                entries: 0,
            };
            for row in rows {
                let mut cursor = 0;
                R::write_row(row, &self.layout, &mut cursor, &mut ctx)?;
            }
            ctx.tot_bytes
        };
        self.state.tree.tree.entries += rows.len() as i64;
        self.state.tree.tree.tot_bytes += written;
        self.state.bytes_since_save += written;
        Ok(())
    }

    /// Append every row yielded by `iter`.
    pub fn fill_iter<I>(&mut self, iter: I) -> crate::Result<()>
    where
        I: IntoIterator<Item = R>,
    {
        for row in iter {
            self.fill(&row)?;
        }
        Ok(())
    }

    /// Flush all active baskets and write an incremental `TTree` cycle to disk.
    ///
    /// Writing may continue afterwards; subsequent rows start fresh baskets
    /// and the next checkpoint or [`finish`](Self::finish) writes a newer cycle.
    pub fn auto_save(&mut self) -> crate::Result<()> {
        self.state.flush_and_checkpoint(false)
    }

    /// Flush remaining baskets and write the final `TTree` header to the file.
    pub fn finish(mut self) -> crate::Result<()> {
        self.state.flush_and_checkpoint(true)
    }
}

/// Typed, copyable handle identifying a column registered on a [`DynamicTreeFiller`].
pub struct ColumnHandle<T> {
    index: usize,
    _marker: PhantomData<fn(&T)>,
}

impl<T> Copy for ColumnHandle<T> {}

impl<T> Clone for ColumnHandle<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> fmt::Debug for ColumnHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ColumnHandle")
            .field("index", &self.index)
            .finish()
    }
}

/// Runtime-schema streaming push writer for a `TTree` (useful when branch names
/// and types are determined dynamically, e.g. Geant4 ntuples).
///
/// Register all columns via [`add_column`](Self::add_column), then for each row
/// call [`push`](Self::push) once per column followed by [`end_row`](Self::end_row).
/// Call [`finish`](Self::finish) to write the final `TTree` header.
#[must_use = "call finish() to write the final TTree header to the file"]
pub struct DynamicTreeFiller<'f> {
    state: PushTreeState<'f>,
    col_pushed: Vec<bool>,
    started_filling: bool,
}

impl<'f> DynamicTreeFiller<'f> {
    /// Create a new `DynamicTreeFiller` writing a top-level `TTree` named `name`.
    pub fn new(file: &'f mut RootFile, name: &str) -> crate::Result<Self> {
        let state = PushTreeState::new_in_dir(file, name, None)?;
        Ok(Self {
            state,
            col_pushed: Vec::new(),
            started_filling: false,
        })
    }

    /// Create a new `DynamicTreeFiller` at a hierarchical path (e.g. `"sim/hits/events"`),
    /// creating any missing parent directories.
    pub fn new_at(file: &'f mut RootFile, path: &str) -> crate::Result<Self> {
        let state = PushTreeState::new_in_dir(file, path, None)?;
        Ok(Self {
            state,
            col_pushed: Vec::new(),
            started_filling: false,
        })
    }

    /// Set the basket size (in bytes, clamped to ROOT's 100-byte minimum) for
    /// subsequently registered columns.
    pub fn with_basket_size(mut self, basket_size: i32) -> Self {
        self.state.tree.set_basket_size(basket_size);
        self
    }

    /// Automatically call [`auto_save`](Self::auto_save) whenever at least
    /// `bytes` uncompressed bytes have been written since the last checkpoint.
    /// Values `<= 0` disable automatic checkpointing.
    pub fn with_auto_save_bytes(mut self, bytes: i64) -> Self {
        self.state.set_auto_save_bytes(bytes);
        self
    }

    /// Register a new column and return its typed [`ColumnHandle`].
    ///
    /// Returns an error if called after the first [`push`](Self::push).
    pub fn add_column<T: Marshaler + 'static>(
        &mut self,
        name: &str,
    ) -> crate::Result<ColumnHandle<T>> {
        if self.started_filling {
            return Err(crate::Error::Format(
                "DynamicTreeFiller::add_column cannot be called after filling has started".into(),
            ));
        }
        let index = self.state.tree.add_push_branch::<T>(name);
        self.col_pushed.push(false);
        Ok(ColumnHandle {
            index,
            _marker: PhantomData,
        })
    }

    /// Push a value for `col` in the current row.
    ///
    /// Returns an error if `col` does not belong to this filler or has already
    /// been pushed for the current row.
    #[inline]
    pub fn push<T: Marshaler>(&mut self, col: ColumnHandle<T>, value: &T) -> crate::Result<()> {
        let pushed = self.col_pushed.get_mut(col.index).ok_or_else(|| {
            crate::Error::Format(format!(
                "DynamicTreeFiller column index {} out of bounds",
                col.index
            ))
        })?;
        if *pushed {
            return Err(crate::Error::Format(format!(
                "DynamicTreeFiller column {} was already pushed for the current row",
                col.index
            )));
        }
        self.started_filling = true;
        let written = {
            let tree_name = self.state.tree.tree.named.name();
            let branches = &mut self.state.tree.tree.branches;
            let branch = branches.get_mut(col.index).ok_or_else(|| {
                crate::Error::Format(format!(
                    "DynamicTreeFiller branch index {} out of bounds",
                    col.index
                ))
            })?;
            branch.push_item(value, tree_name, self.state.file, self.state.seek_pdir)? as i64
        };
        *pushed = true;
        self.state.tree.tree.tot_bytes += written;
        self.state.bytes_since_save += written;
        Ok(())
    }

    /// Finalize the current row after every registered column has been pushed.
    pub fn end_row(&mut self) -> crate::Result<()> {
        if self.col_pushed.is_empty() {
            return Err(crate::Error::Format(
                "DynamicTreeFiller::end_row called with no registered columns".into(),
            ));
        }
        if let Some(missing) = self.col_pushed.iter().position(|&p| !p) {
            return Err(crate::Error::Format(format!(
                "DynamicTreeFiller::end_row missing value for column index {missing}"
            )));
        }
        self.col_pushed.fill(false);
        self.state.tree.tree.entries += 1;
        self.state.maybe_auto_save()
    }

    /// Number of completed rows written so far.
    pub fn entries(&self) -> i64 {
        self.state.entries()
    }

    /// Flush all active baskets and write an incremental `TTree` cycle to disk.
    ///
    /// Returns an error if a partial row is currently in progress.
    pub fn auto_save(&mut self) -> crate::Result<()> {
        if self.col_pushed.iter().any(|&p| p) {
            return Err(crate::Error::Format(
                "DynamicTreeFiller::auto_save called with an incomplete row".into(),
            ));
        }
        self.state.flush_and_checkpoint(false)
    }

    /// Flush remaining baskets and write the final `TTree` header to the file.
    ///
    /// Returns an error if a partial row is currently in progress.
    pub fn finish(mut self) -> crate::Result<()> {
        if self.col_pushed.iter().any(|&p| p) {
            return Err(crate::Error::Format(
                "DynamicTreeFiller::finish called with an incomplete row".into(),
            ));
        }
        self.state.flush_and_checkpoint(true)
    }
}
