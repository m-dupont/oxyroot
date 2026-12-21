// Recursive split-child hierarchy builders of the split (columnar) branch
// writer (ROOT 6.40.06 `TBranchElement::Unroll` ELIDED model): the
// top-level unroll, the `kObjectNode` groups, the `kSTLNode` /
// `kSTLMemberNode` split `Vec<Inner>` hierarchies, the leaf builders, the
// validation helpers and the streamer-element metadata lookups.
//
// Pure code motion out of the former `split_prepare.rs` (same crate
// paths, same items, same visibility), split into three cohesive
// submodules:
//
// * [`unroll`] — the top-level field dispatch and the `kObjectNode`
//   group unrolling;
// * [`stl`] — the split `std::vector<Inner>` hierarchy builders and the
//   element-field validation helpers;
// * [`leaf`] — the `kObjectNode` / unsplit-struct / plain leaf child
//   builders, the ROOT metadata helpers and the leaf reference keys.

pub(crate) mod leaf;
pub(crate) mod stl;
pub(crate) mod unroll;

pub(crate) use unroll::build_split_children;
