use crate::error::Error::BranchNotFound;
use crate::{BranchName, Marshaler, ReaderTree, Slice, UnmarshalerInto};

pub enum ReadFromTreeResult<T> {
    OneValue(T),
    Slice(Slice<T>),
}

impl<T> ReadFromTreeResult<T> {
    /// Extract the single value from [`ReadFromTreeResult::OneValue`].
    ///
    /// # Panics
    ///
    /// Panics if this result holds a [`ReadFromTreeResult::Slice`] variant.
    /// Use [`try_unwrap`](#method.try_unwrap) for fallible extraction.
    #[cfg_attr(
        not(test),
        expect(
            clippy::panic,
            reason = "legacy panicking wrapper for ReadFromTreeResult::unwrap"
        )
    )]
    pub fn unwrap(self) -> T {
        match self {
            ReadFromTreeResult::OneValue(v) => v,
            ReadFromTreeResult::Slice(_) => {
                panic!("should not be here ")
            }
        }
    }

    /// Extract the slice from [`ReadFromTreeResult::Slice`].
    ///
    /// # Panics
    ///
    /// Panics if this result holds a [`ReadFromTreeResult::OneValue`] variant.
    /// Use [`try_unwrap_slice`](#method.try_unwrap_slice) for fallible extraction.
    #[cfg_attr(
        not(test),
        expect(
            clippy::panic,
            reason = "legacy panicking wrapper for ReadFromTreeResult::unwrap_slice"
        )
    )]
    pub fn unwrap_slice(self) -> Slice<T> {
        match self {
            ReadFromTreeResult::OneValue(_v) => panic!("should not be here "),
            ReadFromTreeResult::Slice(b) => b,
        }
    }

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
/// Rust values via [`ReadFromTree::from_tree`] or fallibly via
/// [`ReadFromTree::try_from_tree`].
///
/// A blanket implementation exists for every `T: UnmarshalerInto<Item = T>` (reading a
/// single branch). Enable `features = ["derive"]` to derive `#[derive(ReadFromTree)]` on
/// structs with named fields, with branch mapping customizable via `#[oxyroot(...)]`
/// attributes (`rename`, `branch_prefix`, `absolute_name`, `slicable`).
pub trait ReadFromTree<'a> {
    /// Stream all entries of the `branch_name` column from `tree`, wrapping each
    /// entry in a [`ReadFromTreeResult::OneValue`].
    ///
    /// # Panics
    ///
    /// Panics if reading, decompressing, or unmarshaling an entry fails during
    /// iteration (for example on a corrupted basket or missing file reader). Use
    /// [`ReadFromTree::try_from_branch_tree`] for fallible iteration.
    fn from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
    where
        Self: Sized;

    /// Stream all entries of the `branch_name` column from `tree`, wrapping each
    /// entry in a [`ReadFromTreeResult::OneValue`].
    ///
    /// # Panics
    ///
    /// Panics if reading, decompressing, or unmarshaling an entry fails during
    /// iteration (for example on a corrupted basket or missing file reader). Use
    /// [`ReadFromTree::try_from_branch_tree_sliced`] for fallible iteration.
    fn from_branch_tree_sliced(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
    where
        Self: Sized;

    /// Fallible counterpart to [`ReadFromTree::from_branch_tree`].
    ///
    /// The default implementation wraps [`ReadFromTree::from_branch_tree`] so
    /// external manual implementations remain source-compatible; the blanket
    /// implementation and `#[derive(ReadFromTree)]` override this with an
    /// unwrap-free path backed by [`Branch::try_as_iter`](crate::Branch::try_as_iter).
    fn try_from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        Ok(Self::from_branch_tree(tree, branch_name)?.map(Ok))
    }

    /// Fallible counterpart to [`ReadFromTree::from_branch_tree_sliced`].
    ///
    /// The default implementation wraps [`ReadFromTree::from_branch_tree_sliced`]
    /// so external manual implementations remain source-compatible; the blanket
    /// implementation and `#[derive(ReadFromTree)]` override this with an
    /// unwrap-free path backed by [`Branch::try_as_iter`](crate::Branch::try_as_iter).
    fn try_from_branch_tree_sliced(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>>
    where
        Self: Sized,
    {
        Ok(Self::from_branch_tree_sliced(tree, branch_name)?.map(Ok))
    }

    /// Stream all entries from `tree`, yielding `crate::Result<Self>` per entry
    /// so basket I/O, decompression, or unmarshaling errors are returned instead
    /// of panicking.
    fn try_from_tree(
        tree: &'a crate::ReaderTree,
    ) -> crate::Result<impl Iterator<Item = crate::Result<Self>>>
    where
        Self: Sized,
    {
        Ok(Self::try_from_branch_tree(tree, BranchName::new())?
            .map(|res| res.and_then(ReadFromTreeResult::try_unwrap)))
    }

    /// Stream all entries from `tree`, yielding one `Self` per entry.
    ///
    /// # Panics
    ///
    /// Panics if reading, decompressing, or unmarshaling an entry fails during
    /// iteration. Use [`ReadFromTree::try_from_tree`] for fallible iteration.
    #[cfg_attr(
        not(test),
        expect(
            clippy::panic,
            reason = "legacy panicking wrapper for ReadFromTree::from_tree"
        )
    )]
    fn from_tree(tree: &'a crate::ReaderTree) -> crate::Result<impl Iterator<Item = Self>>
    where
        Self: Sized,
    {
        Ok(
            Self::from_branch_tree(tree, BranchName::new())?.map(|t| match t {
                ReadFromTreeResult::OneValue(v) => v,
                ReadFromTreeResult::Slice(_) => {
                    panic!("should not be here ")
                }
            }),
        )
    }
}

pub trait WriteToTree {
    fn to_tree<'a>(
        it: impl IntoIterator<Item = Self, IntoIter: 'a>,
        tree: &mut crate::WriterTree<'a>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        Self::to_branch_tree(it, tree, None)
    }

    fn to_branch_tree<'a>(
        it: impl IntoIterator<Item = Self, IntoIter: 'a>,
        tree: &mut crate::WriterTree<'a>,
        branch_name: Option<&str>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a;
}

impl<'a, T> ReadFromTree<'a> for T
where
    T: UnmarshalerInto<Item = T> + 'a,
{
    #[cfg_attr(
        not(test),
        expect(
            clippy::expect_used,
            reason = "legacy panicking wrapper for ReadFromTree::from_branch_tree"
        )
    )]
    fn from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>> {
        Ok(Self::try_from_branch_tree(tree, branch_name)?.map(|res| {
            res.expect(
                "failed to decode tree entry; use ReadFromTree::try_from_tree for fallible iteration",
            )
        }))
    }

    /// this implementation exists to satisfy the compiler whcih need a concrete return type.
    #[cfg_attr(
        not(test),
        expect(
            clippy::expect_used,
            reason = "legacy panicking wrapper for ReadFromTree::from_branch_tree_sliced"
        )
    )]
    fn from_branch_tree_sliced(
        tree: &'a ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
    where
        Self: Sized,
    {
        Ok(Self::try_from_branch_tree_sliced(tree, branch_name)?.map(|res| {
            res.expect(
                "failed to decode tree entry; use ReadFromTree::try_from_tree for fallible iteration",
            )
        }))
    }

    fn try_from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = crate::Result<ReadFromTreeResult<Self>>>> {
        let final_branch_name = branch_name.final_name();

        Ok(tree
            .branch(&final_branch_name)
            .ok_or(BranchNotFound {
                name: final_branch_name,
            })?
            .try_as_iter::<T>()?
            .map(|res| res.map(ReadFromTreeResult::OneValue)))
    }

    /// this implementation exists to satisfy the compiler whcih need a concrete return type.
    fn try_from_branch_tree_sliced(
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
            .try_as_iter::<T>()?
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
}
