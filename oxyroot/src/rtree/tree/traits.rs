use crate::error::Error::BranchNotFound;
use crate::{BranchName, Marshaler, ReaderTree, Slice, UnmarshalerInto};

pub enum ReadFromTreeResult<T> {
    OneValue(T),
    Slice(Slice<T>),
}

impl<T> ReadFromTreeResult<T> {
    pub fn unwrap(self) -> T {
        match self {
            ReadFromTreeResult::OneValue(v) => v,
            ReadFromTreeResult::Slice(_) => {
                panic!("should not be here ")
            }
        }
    }

    pub fn unwrap_slice(self) -> Slice<T> {
        match self {
            ReadFromTreeResult::OneValue(_v) => panic!("should not be here "),
            ReadFromTreeResult::Slice(b) => b,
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
    fn from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
    where
        Self: Sized;

    fn from_branch_tree_sliced(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
    where
        Self: Sized;

    /// Stream all entries from `tree`, yielding one `Self` per entry.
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
    fn from_branch_tree(
        tree: &'a crate::ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>> {
        let final_branch_name = branch_name.final_name();

        Ok(tree
            .branch(&final_branch_name)
            .ok_or(BranchNotFound {
                name: final_branch_name,
            })?
            .as_iter::<T>()?
            .map(|t| ReadFromTreeResult::OneValue(t)))
    }

    /// this implementation exists to satisfy the compiler whcih need a concrete return type.
    fn from_branch_tree_sliced(
        tree: &'a ReaderTree,
        branch_name: BranchName,
    ) -> crate::Result<impl Iterator<Item = ReadFromTreeResult<Self>>>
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
            .map(|t| ReadFromTreeResult::OneValue(t)))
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
    fn to_branch_tree<'a>(
        it: impl IntoIterator<Item = T, IntoIter: 'a>,
        tree: &mut crate::WriterTree<'a>,
        branch_name: Option<&str>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        tree.new_branch(branch_name.unwrap(), it);
        Ok(())
    }
}
