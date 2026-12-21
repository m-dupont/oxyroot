// Recursive top-level unroll of a split struct (ROOT 6.40.06
// `TBranchElement::Unroll` ELIDED model, probe-confirmed): `build_split_children`
// dispatches every field of the split struct to the leaf / `kObjectNode` /
// `kSTLNode` builders, and `unroll_group_fields` unrolls the fields of a
// nested struct inside a `kObjectNode`.
//
// Pure code motion out of the former `split_prepare.rs` (same crate
// paths, same items, same visibility).

use super::super::types::{SplitChild, SplitCtx, SplitLeafCtx, SplitPreparation, StreamedSplitCtx};
use super::leaf::{
    build_kobject_node, build_leaf_child, build_unsplit_struct_leaf, field_streamer_type,
};
use super::stl::{StlVecNames, build_stl_vec_child, validate_nested_fields};

/// ROOT `Unroll` child branch name of a field of a struct split at level
/// `parent_level`: a parent name without a trailing dot yields bare child
/// names (`"evt"` -> `"id"`, `"pos[3]"`), a parent name ending with a dot
/// yields `<parent>.<field>` (probe-confirmed at every nesting depth); the
/// array dimension `[N]` of an array field is appended to the child name.
fn split_child_name(dot_prefix: &str, f: &crate::rbytes::StructField) -> String {
    let base = if dot_prefix.is_empty() {
        f.name.to_string()
    } else {
        format!("{}.{}", dot_prefix, f.name)
    };
    match f.array_len {
        Some(n) => format!("{}[{}]", base, n),
        None => base,
    }
}

/// Recursively build the `SplitChild` hierarchy of a split struct (Lot 7c-1,
/// ROOT 6.40.06 `TBranchElement::Unroll` ELIDED model, probe-confirmed):
///
/// * `parent_level` is the `fSplitLevel` of the split parent struct. A direct
///   child of the split parent carries `parent_level - 1` (probe: `id` sl = 98
///   at parent 99); an object-element field with `parent_level > 1` splits
///   into a `kObjectNode` sub-branch (`fType = 2`, `fStreamerType = 62`
///   `kAny`, `fSplitLevel = parent_level - 1`, `fEntryOffsetLen = 1000`, no
///   leaves) carrying the PARENT class name/checksum (ROOT `Unroll` elides the
///   nested class — `clParent` is threaded unchanged);
/// * INSIDE a `kObjectNode` (recursed with `parent_level = 0`) EVERY field is
///   a leaf `TBranchElement` with `fSplitLevel = 0` (ROOT `Unroll` is called
///   with splitlevel 0 inside the object node), and a nested struct field is
///   ELIDED: its fields are unrolled directly into the kObjectNode's children
///   (dot-joined names, the nested class's own `TStreamerInfo` checksum, the
///   kObjectNode's OWN element class as `fParentName` — ROOT reference
///   `rootwrite.root`: `mid.mid_id` parentname=Mid7c, elided `mid.inner.*`
///   parentname=Mid7c);
/// * `[Inner; N]` is ALWAYS a single unsplit leaf `TBranchElement`
///   (`fStreamerType = 82` `kOffsetL + kAny`, `fSplitLevel = 0`, leaf
///   `fLen = N` / `fLeafType = 82`), never split (probe);
/// * a `String`, 1D `Vec<T>` (primitive elements) or `[T; N]`-primitive field
///   is a leaf child (Lot 7a/7b); a `Vec<Inner>` field is split into a
///   `kSTLNode` + `kSTLMemberNode` hierarchy when the remaining split level
///   is `>= 2` and kept a single unsplit leaf at level 1 (Lot 7c-2). A
///   `Vec<Inner>` whose ELEMENT struct carries a field ROOT cannot split is
///   rejected with `Err`.
///
/// The `children` vector is filled in field order; `path` is the FULL field
/// path of the fields relative to the TOP struct item (a `kObjectNode`
/// group's children carry the group's field index prepended, so the write
/// loop can pass the plain growing `base` as the marshal path).
pub(crate) fn build_split_children<'a>(
    fields: &[crate::rbytes::StructField],
    streamer: &crate::rdict::StreamerInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let dot_prefix = ctx.dot_prefix;
    for (idx, f) in fields.iter().enumerate() {
        let child_name = split_child_name(dot_prefix, f);
        if let Some(nested) = &f.nested {
            if f.vec.is_some() {
                // `Vec<Inner>` field (Lot 7c-2): the derive sets BOTH the
                // `vec` collection descriptor and the `nested` struct
                // descriptor on such a field (the streamer builder dispatches
                // on the `vec` arm, so the `TStreamerSTL` `vector<Inner>`
                // element wins).
                //
                // The depth rule (ROOT 6.40.06 probe): at a REMAINING split
                // level of 1 the vector stays a SINGLE unsplit leaf (the whole
                // `std::vector<Inner>` is one class-buffer frame per entry,
                // marshaled through `marshal_field_path` ->
                // `write_struct_vec_nested_member`); at a remaining level of
                // 2 or more it splits into a `kSTLNode` count branch plus one
                // `kSTLMemberNode` column branch per splittable element field.
                if parent_level > 1 {
                    build_stl_vec_child(
                        &StlVecNames {
                            stl_name: &child_name,
                            // A top-level field: the path is just its index.
                            path: vec![idx],
                        },
                        idx,
                        nested,
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level,
                            dot_prefix,
                        },
                        prep,
                        children,
                        parent_level,
                    )?;
                } else {
                    // Remaining split level <= 1: single unsplit leaf.
                    let stype = match field_streamer_type(streamer, idx) {
                        Some(stype) => stype,
                        None => {
                            return Err(crate::Error::Format(format!(
                                "WriterTree::new_branch_with_split: field '{}' of struct '{}' \
                                 has no resolvable streamer element type",
                                f.name, class_name
                            )));
                        }
                    };
                    let child = build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx { idx, streamer },
                        stype,
                        class_name,
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level,
                            dot_prefix,
                        },
                        prep,
                    )?;
                    children.push(SplitChild::Leaf {
                        path: vec![idx],
                        child: Box::new(child),
                    });
                }
                continue;
            }
            if f.array_len.is_some() {
                // `[Inner; N]` fixed array of a nested struct: the derive
                // sets BOTH the nested descriptor and the array length. ROOT
                // 6.40.06 always writes such a field as a SINGLE unsplit
                // leaf `TBranchElement` (probe: `fStreamerType = 82`
                // `kOffsetL + kAny`, leaf `fLen = N`, `fEntryOffsetLen =
                // 1000`), never a `kObjectNode`, at any split level: route
                // it through the plain leaf builder below.
                let stype = match field_streamer_type(streamer, idx) {
                    Some(stype) => stype,
                    None => {
                        return Err(crate::Error::Format(format!(
                            "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                             resolvable streamer element type",
                            f.name, class_name
                        )));
                    }
                };
                children.push(SplitChild::Leaf {
                    path: vec![idx],
                    child: build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx { idx, streamer },
                        stype,
                        class_name,
                        // `[Inner; N]` is `CannotSplit` in ROOT (an offset
                        // array of `kAny` objects, `TStreamerElement::
                        // CannotSplit`): it ALWAYS carries `fSplitLevel = 0`,
                        // even as a direct child of a split parent (probe:
                        // `pair[2]` sl = 0 at parent 99).
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level: 0,
                            dot_prefix,
                        },
                        prep,
                    )?
                    .into(),
                });
                continue;
            }
            // Nested struct field: validate its own fields recursively first.
            // A `Vec<Inner>` field is split (Lot 7c-2), so what this rejects
            // is a `Vec<Inner>` whose ELEMENT struct carries a field ROOT
            // cannot split inside a `kSTLMemberNode` column.
            validate_nested_fields(nested.fields, nested.class_name)?;
            if parent_level > 1 {
                // Nested struct field of a struct split at level > 1: split
                // into a `kObjectNode` sub-branch (ROOT 6.40.06 probe).
                build_kobject_node(
                    &child_name,
                    idx,
                    nested,
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        // The `kObjectNode`'s own `fSplitLevel` is
                        // `parent_level - 1` (ROOT `Unroll`); the ctx is
                        // only used for the class name / checksum /
                        // class version here.
                        child_level: parent_level - 1,
                        dot_prefix,
                    },
                    prep,
                    children,
                    parent_level,
                )?;
            } else {
                // Remaining split level <= 1: single unsplit leaf
                // `TBranchElement` carrying the whole nested struct as one
                // class-buffer frame per entry (probe `evt_s1.primary`).
                let child = build_unsplit_struct_leaf(
                    &child_name,
                    f,
                    SplitLeafCtx { idx, streamer },
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        child_level,
                        dot_prefix,
                    },
                    prep,
                )?;
                children.push(SplitChild::Leaf {
                    path: vec![idx],
                    child: Box::new(child),
                });
            }
        } else {
            // Primitive / String / Vec<T>-primitive / [T; N]-primitive /
            // [Inner; N] (routed explicitly above) field: plain leaf child
            // branch.
            let stype = match field_streamer_type(streamer, idx) {
                Some(stype) => stype,
                None => {
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                         resolvable streamer element type",
                        f.name, class_name
                    )));
                }
            };
            children.push(SplitChild::Leaf {
                path: vec![idx],
                child: build_leaf_child(
                    &child_name,
                    f,
                    SplitLeafCtx { idx, streamer },
                    stype,
                    class_name,
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        child_level,
                        dot_prefix,
                    },
                    prep,
                )?
                .into(),
            });
        }
    }
    Ok(())
}

/// Recursively unroll the fields of a nested struct inside a `kObjectNode`
/// (ROOT 6.40.06 `TBranchElement::Unroll` elided model): a primitive/`String`
/// field is a leaf child branch; a plain nested struct field is ELIDED — its
/// own fields are unrolled directly into the same `kObjectNode` children
/// (dot-joined names, the nested class's own `TStreamerInfo` checksum and
/// class version, the `kObjectNode`'s own element class as `fParentName` —
/// ROOT reference: `mid.mid_id` parentname=Mid7c, elided `mid.inner.*`
/// parentname=Mid7c); a `[Inner; N]` field is a single unsplit leaf child. A
/// `Vec<Inner>` field is split into a `kSTLNode` + `kSTLMemberNode` hierarchy
/// at this depth (Lot 7c-2), with its full path relative to the TOP struct
/// item; an ELEMENT field ROOT cannot split is rejected with `Err`.
///
/// `base_path` is the FULL field path of the unrolled struct relative to the
/// TOP struct item (the `kObjectNode`'s own field index): every leaf child
/// gets `base_path ++ [idx]` as its `path`, so the write loop can pass the
/// plain growing `base` as the marshal path.
pub(super) fn unroll_group_fields<'a>(
    fields: &[crate::rbytes::StructField],
    lctx: &StreamedSplitCtx<'_, '_>,
    class_name: &str,
    parent_class: &str,
    base_path: &[usize],
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
) -> crate::Result<()> {
    let dot_prefix = lctx.ctx.dot_prefix;
    // Per-level context of the unrolled struct: its own `TStreamerInfo`
    // checksum/class version, splitlevel 0 children (ROOT `Unroll` is
    // called with splitlevel 0 inside a `kObjectNode`), and its own name as
    // the children's name prefix.
    let level_ctx = lctx.ctx.group_child(lctx.streamer, class_name, dot_prefix);
    for (idx, f) in fields.iter().enumerate() {
        let child_name = split_child_name(dot_prefix, f);
        let mut path = base_path.to_vec();
        path.push(idx);
        if let Some(nested) = &f.nested {
            if f.vec.is_some() {
                // `Vec<Inner>` field of a struct unrolled inside a
                // `kObjectNode` (Lot 7c-2). The derive sets BOTH the `vec`
                // collection descriptor and the `nested` struct descriptor on
                // such a field, so this arm IS reachable (the streamer
                // builder dispatches on the `vec` arm).
                //
                // The Ground Truth probe splits a `Vec<Inner>` reached through
                // a nested struct exactly like a top-level one: a `kSTLNode`
                // count branch (`mid.sub_hits`, `evt_dot.mid.sub_hits`) plus
                // one `kSTLMemberNode` column per splittable element field.
                build_stl_vec_child(
                    &StlVecNames {
                        stl_name: &child_name,
                        // The FULL path of the `Vec<Inner>` relative to the
                        // TOP struct item is `path` itself (already built as
                        // `base_path ++ [idx]` by the group unrolling).
                        path: path.clone(),
                    },
                    idx,
                    nested,
                    &level_ctx,
                    prep,
                    children,
                    // Inside a `kObjectNode` the unroll runs with
                    // `child_level = 0`, but a split `std::vector` still needs
                    // a non-zero level to trigger the `kSTLNode` hierarchy:
                    // ROOT splits it whenever the field is reached through a
                    // branch built at splitlevel > 1. The `kSTLNode` carries
                    // `parent_level - 1` like every other split child.
                    2,
                )?;
                continue;
            }
            if f.array_len.is_some() {
                // `[Inner; N]` fixed array: single unsplit leaf child
                // (ROOT `CannotSplit`, `fSplitLevel = 0`), like the top-level
                // arm of `build_split_children`.
                let stype = match field_streamer_type(lctx.streamer, idx) {
                    Some(stype) => stype,
                    None => {
                        return Err(crate::Error::Format(format!(
                            "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                             resolvable streamer element type",
                            f.name, class_name
                        )));
                    }
                };
                children.push(SplitChild::Leaf {
                    path,
                    child: build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx {
                            idx,
                            streamer: lctx.streamer,
                        },
                        stype,
                        parent_class,
                        &level_ctx,
                        prep,
                    )?
                    .into(),
                });
                continue;
            }
            // ELIDED nested struct field: unroll its fields directly into
            // the kObjectNode's children (ROOT `Unroll` elides the class:
            // `clParent` stays the kObjectNode's parent class at every
            // depth, the leaf checksum follows the owning struct's
            // `TStreamerInfo`).
            let nested_infos = crate::rdict::streamers::make_struct_streamer_infos(
                ni_class(nested),
                nested.fields,
            )
            .map_err(|e| crate::Error::Format(e.to_string()))?;
            for si in &nested_infos.1 {
                prep.add_streamer(si.clone());
            }
            let nested_ctx = level_ctx.group_child(&nested_infos.0, ni_class(nested), &child_name);
            unroll_group_fields(
                nested.fields,
                &StreamedSplitCtx {
                    ctx: &nested_ctx,
                    streamer: &nested_infos.0,
                },
                ni_class(nested),
                parent_class,
                &path,
                prep,
                children,
            )?;
            continue;
        }
        // Primitive / String / Vec<T>-primitive field: plain leaf child.
        let stype = match field_streamer_type(lctx.streamer, idx) {
            Some(stype) => stype,
            None => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                     resolvable streamer element type",
                    f.name, class_name
                )));
            }
        };
        children.push(SplitChild::Leaf {
            path,
            child: build_leaf_child(
                &child_name,
                f,
                SplitLeafCtx {
                    idx,
                    streamer: lctx.streamer,
                },
                stype,
                parent_class,
                &level_ctx,
                prep,
            )?
            .into(),
        });
    }
    Ok(())
}

/// ROOT class name of a nested struct descriptor (helper for the recursive
/// unroll, avoids the borrow of `nested` fields while calling
/// `make_struct_streamer_infos`).
fn ni_class(ni: &crate::rbytes::NestedStructInfo) -> &'static str {
    ni.class_name
}
