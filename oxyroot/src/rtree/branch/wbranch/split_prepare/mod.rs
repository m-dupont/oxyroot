// Split-preparation half of the split (columnar) branch writer: the
// child-branch hierarchy builders of a split `TBranchElement` and the
// `PreparedSplitBranch` produced by `WSplitBranch::prepare_split_branch`.
//
// The module is split into cohesive submodules (pure code motion: same
// crate paths, same items, same visibility, re-exported here so the
// `crate::rtree::branch::wbranch::split_prepare::*` paths keep resolving):
//
// * [`types`] — the `SplitChild` enum, the build/validation context types,
//   the per-child write / clone / flush / leaf-collect logic and the leaf
//   reference keys;
// * [`build`] — the recursive `TBranchElement::Unroll`-model child branch
//   builders (top-level unroll, `kObjectNode` groups, `kSTLNode` /
//   `kSTLMemberNode` split `Vec<Inner>` hierarchies, leaf builders,
//   validation helpers and streamer-element metadata);
// * [`prepare`] — the `PreparedSplitBranch` build context and the
//   `WSplitBranch::prepare_split_branch` fallible half of the split build.

pub(crate) mod build;
pub(crate) mod prepare;
pub(crate) mod types;

#[cfg(all(test, feature = "derive"))]
pub(crate) use build::leaf::leaf_ptr;
pub(crate) use prepare::PreparedSplitBranch;
pub(crate) use types::{SplitChild, collect_branch_leaves, split_child_branch, write_split_child};
