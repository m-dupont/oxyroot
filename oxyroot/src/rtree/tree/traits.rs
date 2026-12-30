use crate::error::Error::BranchNotFound;
use crate::{BranchName, Marshaler, ReaderTree, Slice, UnmarshalerInto};

/// Yielded by [`ReadFromTree::from_branch_tree`] and
/// [`ReadFromTree::from_branch_tree_sliced`].
pub enum ReadFromTreeResult<T> {
    /// A single value decoded for the current entry.
    OneValue(T),
    /// A slice of values decoded for the current entry (used with
    /// `#[oxyroot(slicable = "...")]`).
    Slice(Slice<T>),
}

impl<T> ReadFromTreeResult<T> {
    /// Extract the single value variant, returning [`crate::Error::Format`] if
    /// this result holds a [`Slice`].
    pub fn try_unwrap(self) -> crate::Result<T> {
        match self {
            ReadFromTreeResult::OneValue(v) => Ok(v),
            ReadFromTreeResult::Slice(_) => Err(crate::error::Error::Format(
                "expected single ReadFromTreeResult::OneValue, got Slice".to_string(),
            )),
        }
    }

    /// Extract the slice variant, returning [`crate::Error::Format`] if this
    /// result holds a single value.
    pub fn try_unwrap_slice(self) -> crate::Result<Slice<T>> {
        match self {
            ReadFromTreeResult::OneValue(_) => Err(crate::error::Error::Format(
                "expected ReadFromTreeResult::Slice, got OneValue".to_string(),
            )),
            ReadFromTreeResult::Slice(b) => Ok(b),
        }
    }
}

/// Trait for reading entries across one or more [`TTree`](ReaderTree) branches into
/// Rust values via [`ReadFromTree::from_tree`].
///
/// A blanket implementation exists for every `T: UnmarshalerInto<Item = T>` (reading a
/// single branch). Enable `features = ["derive"]` to derive `#[derive(ReadFromTree)]` on
/// structs with named fields, with branch mapping customizable via `#[oxyroot(...)]`
/// attributes (`rename`, `branch_prefix`, `absolute_name`, `slicable`).
pub trait ReadFromTree<'a> {
    /// Stream all entries of the `branch_name` column from `tree`, yielding
    /// `crate::Result<ReadFromTreeResult<Self>>` per entry so basket I/O,
    /// decompression, or unmarshaling errors are returned instead of panicking.
    fn from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized;

    /// Stream all entries of the `branch_name` column from `tree` in sliced mode,
    /// yielding `crate::Result<ReadFromTreeResult<Self>>` per entry so basket I/O,
    /// decompression, or unmarshaling errors are returned instead of panicking.
    fn from_branch_tree_sliced(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized;

    /// Stream all entries from `tree`, yielding `crate::Result<Self>` per entry
    /// so basket I/O, decompression, or unmarshaling errors are returned instead
    /// of panicking.
    fn from_tree(
        tree: &'a crate::ReaderTree,
    ) -> crate::Result<impl Iterator<Item = crate::Result<Self>>>
    where
        Self: Sized,
    {
        Ok(Self::from_branch_tree(tree, BranchName::default())?
            .map(|res| res.and_then(ReadFromTreeResult::try_unwrap)))
    }

    /// Stream entries in `range` (`start..end`) of `branch_name` from `tree`.
    ///
    /// Used by `#[derive(ReadFromTree)]` to propagate range slicing down to
    /// every branch leaf (`Branch::as_iter_range`). Prefer
    /// [`from_tree_range`](Self::from_tree_range) for user code.
    #[doc(hidden)]
    fn from_branch_tree_range(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
        range: std::ops::Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        let skip = usize::try_from(range.start).unwrap_or(usize::MAX);
        let take = usize::try_from(range.end.saturating_sub(range.start)).unwrap_or(usize::MAX);
        Ok(Self::from_branch_tree(tree, branch_name)?
            .skip(skip)
            .take(take))
    }

    /// Stream entries in `range` (`start..end`) of `branch_name` in sliced mode.
    ///
    /// Used by `#[derive(ReadFromTree)]` for `#[oxyroot(slicable = "...")]`
    /// fields. Prefer [`from_tree_range`](Self::from_tree_range) for user code.
    #[doc(hidden)]
    fn from_branch_tree_sliced_range(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
        range: std::ops::Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        let skip = usize::try_from(range.start).unwrap_or(usize::MAX);
        let take = usize::try_from(range.end.saturating_sub(range.start)).unwrap_or(usize::MAX);
        Ok(Self::from_branch_tree_sliced(tree, branch_name)?
            .skip(skip)
            .take(take))
    }

    /// Stream entries in `range` (`start..end`) from `tree`, seeking directly
    /// to overlapping baskets via `fBasketEntry` instead of reading and
    /// decompressing earlier entries.
    ///
    /// Out-of-bounds `end` values are clamped to `tree.entries()`. Prefer
    /// `from_tree_range` over `from_tree(tree)?.skip(start).take(len)` when
    /// slicing into the middle or tail of a large tree.
    fn from_tree_range(
        tree: &'a crate::ReaderTree,
        range: std::ops::Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<Self>>>
    where
        Self: Sized,
    {
        Ok(
            Self::from_branch_tree_range(tree, BranchName::default(), range)?
                .map(|res| res.and_then(ReadFromTreeResult::try_unwrap)),
        )
    }
}

/// Trait for writing Rust structs or values across one or more `TTree`
/// branches.
///
/// Enable `features = ["derive"]` to derive `#[derive(WriteToTree)]` on
/// structs with named fields. Types implementing `WriteToTree` can be written
/// either from an iterator via [`WriterTree`](crate::WriterTree)
/// ([`WriteToTree::to_tree`]) or row-by-row via [`TreeFiller`](crate::TreeFiller).
pub trait WriteToTree {
    /// Register branches on `tree` and write every item yielded by `it`.
    fn to_tree<'a>(
        it: impl IntoIterator<Item = Self, IntoIter: 'a>,
        tree: &mut crate::WriterTree<'a>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        Self::to_branch_tree(it, tree, None)
    }

    /// Like [`to_tree`](Self::to_tree), prefixing child branch names with
    /// `branch_name` when provided.
    fn to_branch_tree<'a>(
        it: impl IntoIterator<Item = Self, IntoIter: 'a>,
        tree: &mut crate::WriterTree<'a>,
        branch_name: Option<&str>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a;

    /// Pre-register the column branches used for direct row-mode writing
    /// (bypassing `Rc<RefCell>` channels).
    #[doc(hidden)]
    fn register_row_branches<'a>(
        _tree: &mut crate::WriterTree<'a>,
        _branch_name: Option<&str>,
        _layout: &mut Vec<usize>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        Err(crate::Error::Format(
            "WriteToTree type does not implement row-mode branch registration".to_string(),
        ))
    }

    /// Push a single value directly into the pre-registered branch indices.
    #[doc(hidden)]
    fn write_row<'a>(
        &self,
        _layout: &[usize],
        _cursor: &mut usize,
        _ctx: &mut crate::rtree::tree::writer::RowWriteCtx<'a, '_, '_>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        Err(crate::Error::Format(
            "WriteToTree type does not implement row-mode writing".to_string(),
        ))
    }
}

impl<'a, T> ReadFromTree<'a> for T
where
    T: UnmarshalerInto<Item = T> + 'a,
{
    fn from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>> {
        let final_branch_name = branch_name.final_name();

        Ok(tree
            .branch(&final_branch_name)
            .ok_or(BranchNotFound {
                name: final_branch_name,
            })?
            .as_iter::<T>()?
            .map(|res| res.map(ReadFromTreeResult::OneValue)))
    }

    /// This implementation exists to satisfy the compiler, which needs a concrete return type.
    fn from_branch_tree_sliced(
        tree: &'a ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        let final_branch_name = branch_name.final_name();
        Ok(tree
            .branch(&final_branch_name)
            .ok_or(BranchNotFound {
                name: final_branch_name,
            })?
            .as_iter::<T>()?
            .map(|res| res.map(ReadFromTreeResult::OneValue)))
    }

    fn from_branch_tree_range(
        tree: &'a ReaderTree,
        branch_name: BranchName,
        range: std::ops::Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        let final_branch_name = branch_name.final_name();
        Ok(tree
            .branch(&final_branch_name)
            .ok_or(BranchNotFound {
                name: final_branch_name,
            })?
            .as_iter_range::<T>(range)?
            .map(|res| res.map(ReadFromTreeResult::OneValue)))
    }

    fn from_branch_tree_sliced_range(
        tree: &'a ReaderTree,
        branch_name: BranchName,
        range: std::ops::Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        let final_branch_name = branch_name.final_name();
        Ok(tree
            .branch(&final_branch_name)
            .ok_or(BranchNotFound {
                name: final_branch_name,
            })?
            .as_iter_range::<T>(range)?
            .map(|res| res.map(ReadFromTreeResult::OneValue)))
    }
}

// impl<'a, T> ReadFromTree<'a> for Sliced<T>
// where
//     T: ReadFromTree<'a>,
// {
//     fn from_branch_tree(
//         tree: &'a ReaderTree,
//         branch_name: BranchName,
//     ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
//     where
//         Self: Sized,
//     {
//         let final_branch_name = branch_name.final_name();
//
//         <Slice<T>>::from_tree(tree, branch_name);
//
//         todo!()
//     }
// }

impl<T> WriteToTree for T
where
    T: Marshaler,
{
    /// Whole-struct branch: delegates to [`WriterTree::new_branch`](crate::WriterTree::new_branch),
    /// so a splittable custom struct is written as a split columnar hierarchy
    /// at [`DEFAULT_SPLIT_LEVEL`](crate::DEFAULT_SPLIT_LEVEL) by default (and an
    /// unsplittable one transparently falls back to the unsplit writer). The
    /// `#[derive(WriteToTree)]` macro generates its own per-field
    /// `to_branch_tree` implementation instead, calling this path only for
    /// primitive field types (which `new_branch` keeps unsplit).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidName`](crate::Error::InvalidName) when no branch
    /// name is supplied. The whole-struct entry point
    /// [`WriteToTree::to_tree`] passes `None`, so a caller that reaches this
    /// blanket implementation through `to_tree` (i.e. a type that does not
    /// `#[derive(WriteToTree)]`) gets an error instead of a panic.
    fn to_branch_tree<'a>(
        it: impl IntoIterator<Item = T, IntoIter: 'a>,
        tree: &mut crate::WriterTree<'a>,
        branch_name: Option<&str>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        let Some(branch_name) = branch_name else {
            return Err(crate::Error::InvalidName(
                "WriteToTree::to_branch_tree requires a branch name".to_string(),
            ));
        };
        tree.new_branch(branch_name, it);
        Ok(())
    }

    fn register_row_branches<'a>(
        tree: &mut crate::WriterTree<'a>,
        branch_name: Option<&str>,
        layout: &mut Vec<usize>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        let Some(branch_name) = branch_name else {
            return Err(crate::Error::InvalidName(
                "WriteToTree::register_row_branches requires a branch name".to_string(),
            ));
        };
        layout.push(tree.add_push_branch::<T>(branch_name));
        Ok(())
    }

    #[inline]
    fn write_row<'a>(
        &self,
        layout: &[usize],
        cursor: &mut usize,
        ctx: &mut crate::rtree::tree::writer::RowWriteCtx<'a, '_, '_>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        let idx = layout.get(*cursor).copied().ok_or_else(|| {
            crate::Error::Format("WriteToTree row layout cursor out of bounds".to_string())
        })?;
        *cursor += 1;
        ctx.push_item(idx, self)
    }
}
