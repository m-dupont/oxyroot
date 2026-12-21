// Shared Lot 7c-2 model, expectations and column decoders (pure code motion).

use anyhow::{Context, Result};
use oxyroot::Marshaler;

/// Expected element count of entry `i`: `i % 5`, so the vector sizes
/// cycle `0, 1, 2, 3, 4` (including the empty vector) and the maximum
/// element count is 4.
pub(super) fn vec7c2_len(i: i32) -> usize {
    (i % 5) as usize
}

/// Element tag of entry `i`, slot `j`: cycles through every string length
/// class ROOT frames differently (empty, short ASCII, multi-byte UTF-8,
/// longer than 255 bytes via the `0xFF` escape + 4-byte BE length path)
/// plus a plain entry-dependent value.
fn hit7c2_tag(i: i32, j: usize) -> String {
    match (i + j as i32) % 5 {
        0 => String::new(),
        1 => "hi".to_string(),
        2 => "h\u{e9}llo \u{1f680}".to_string(),
        3 => "x".repeat(300),
        _ => format!("h{}-{}", i, j),
    }
}

/// Expected `Hit7c2D` element of entry `i`, slot `j` (shared by the
/// compiled ROOT reader and the oxyroot read-back so both sides compute
/// the same expectation; every float is exactly representable in `f32`).
pub(super) fn hit7c2d_value(i: i32, j: usize) -> Hit7c2D {
    Hit7c2D {
        det: i * 17 + j as i32 * 3 - 5,
        edep: (i as f32) * 0.5 + (j as f32) * 0.25,
        pos: [0.1, 0.2],
        tag: hit7c2_tag(i, j),
    }
}

/// The element struct of the Lot 7c-2 differential test: one primitive
/// scalar, a `float[2]` and a `std::string` (the string column exercises
/// the `TStreamerSTLstring` framing of a `kSTLMemberNode`). Field
/// indices: `0 = det`, `1 = edep`, `2 = pos`, `3 = tag`.
#[derive(Marshaler, Debug, PartialEq)]
#[oxyroot(class_name = "Hit7c2D")]
pub(super) struct Hit7c2D {
    pub(super) det: i32,
    pub(super) edep: f32,
    pub(super) pos: [f32; 2],
    pub(super) tag: String,
}

/// The nested holder of the Lot 7c-2 differential test.
#[derive(Marshaler)]
#[oxyroot(class_name = "Mid7c2D")]
pub(super) struct Mid7c2D {
    pub(super) mid_id: i32,
    pub(super) sub_hits: Vec<Hit7c2D>,
}

/// The top-level struct of the Lot 7c-2 differential test.
#[derive(Marshaler)]
#[oxyroot(class_name = "VecEvt7c2D")]
pub(super) struct VecEvt7c2D {
    pub(super) id: i32,
    pub(super) hits: Vec<Hit7c2D>,
    pub(super) mid: Mid7c2D,
}

/// Expected `VecEvt7c2D` value of entry `i` (shared by the compiled ROOT
/// reader and the oxyroot read-back so both sides compute the same
/// expectation): the vector length cycles `0..4`, `mid.sub_hits` uses the
/// element slots offset by one so both columns are distinguished.
pub(super) fn vec_evt7c2d_value(i: i32) -> VecEvt7c2D {
    let n = vec7c2_len(i);
    VecEvt7c2D {
        id: i * 13 - 42,
        hits: (0..n).map(|j| hit7c2d_value(i, j)).collect(),
        mid: Mid7c2D {
            mid_id: i * 19 + 7,
            sub_hits: (0..n).map(|j| hit7c2d_value(i, j + 1)).collect(),
        },
    }
}

/// Largest element count written by any entry of [`vec_evt7c2d_value`]
/// for the first `n` entries: the `fMaximum` of every `kSTLNode` /
/// `kSTLMemberNode` branch.
pub(super) fn vec7c2_max_len(n: i32) -> i32 {
    (0..n).map(|i| vec7c2_len(i) as i32).max().unwrap_or(0)
}

/// The expected `VecEvt7c2D` values of entries `0..n` (the read-back
/// expectation, built from [`vec_evt7c2d_value`]).
pub(super) fn vec7c2d_expectations(n: i32) -> Vec<VecEvt7c2D> {
    (0..n).map(vec_evt7c2d_value).collect()
}

/// One value of a `kSTLMemberNode` / `kSTLNode` column entry, decoded
/// from the basket buffer of one entry.
#[derive(Clone, Debug)]
enum ColVal {
    I32(i32),
    F32(f32),
    Str(String),
}

/// Column kind of a `kSTLMemberNode` / `kSTLNode` entry decode.
#[derive(Clone, Copy)]
enum ColKind {
    /// The bare big-endian `i32` of a `kSTLNode` count column or of a
    /// primitive `kSTLMemberNode` column.
    I32,
    /// A 4-byte float `kSTLMemberNode` column value.
    F32,
    /// One element of a `String` `kSTLMemberNode` column entry. Each
    /// entry basket slice carries its own `TStreamerSTLstring` block
    /// (`[masked u32 count][00][0A][n bare TString]`), including when the
    /// vector is empty (6 bytes `40 00 00 02 00 0a`).
    Str,
}

/// Decode ONE entry of a column branch into its values.
///
/// An entry whose basket slice holds ZERO bytes (a primitive
/// `kSTLMemberNode` column of an entry with an empty vector) yields no
/// value instead of an error: oxyroot records the basket offset of every
/// entry, so an empty entry is a valid 0-byte basket slice.
fn decode_col(r: &mut oxyroot::RBuffer, kind: ColKind) -> oxyroot::MarshallerResult<Vec<ColVal>> {
    if r.is_empty() {
        return Ok(Vec::new());
    }
    match kind {
        ColKind::I32 => {
            // A primitive `kSTLMemberNode` column packs ONE i32 per
            // vector element: read every 4-byte block of the window.
            // (The `kSTLNode` count column window is exactly 4 bytes.)
            let mut out = Vec::with_capacity((r.len() / 4) as usize);
            while r.len() >= 4 {
                out.push(ColVal::I32(r.read_i32()?));
            }
            Ok(out)
        }
        ColKind::F32 => {
            // A `[T; N]` column packs N floats per element: read every
            // 4-byte block of the window until it ends.
            let mut out = Vec::with_capacity((r.len() / 4) as usize);
            while r.len() >= 4 {
                out.push(ColVal::F32(r.read_f32()?));
            }
            Ok(out)
        }
        ColKind::Str => {
            // `TStreamerSTLstring` block PER ENTRY (even when the vector
            // is empty): `[masked u32 count][00][0A][n bare TString]`,
            // exactly the framing of `WBuffer::write_stl_member_strings`.
            // There is NO element-count field: the bare TStrings follow
            // the marker until the entry slice ends, so the block is
            // consumed one TString at a time while bytes remain.
            let _count = r.read_u32()?;
            let m1 = r.read_u8()?;
            let m2 = r.read_u8()?;
            assert_eq!((m1, m2), (0x00, 0x0A), "String column entry marker");
            let mut out = Vec::new();
            while !r.is_empty() {
                out.push(ColVal::Str(r.read_string()?.to_string()));
            }
            Ok(out)
        }
    }
}

/// Decode ONE column of the Lot 7c-2 split hierarchy.
///
/// `name` is resolved through the recursive [`oxyroot::ReaderTree::
/// branch`] lookup; `has_stl_string_header` tells [`decode_col`] whether
/// the basket windows keep the `TStreamerSTLstring` count marker (the raw
/// [`oxyroot::Branch::get_baskets`] path does, `Branch::get_basket`
/// strips it). One item per basket entry; `None` entries carry the
/// per-entry decode error.
fn col_vals(tree: &oxyroot::ReaderTree, name: &str, kind: ColKind) -> Result<Vec<Vec<ColVal>>> {
    let b = tree
        .branch(name)
        .with_context(|| format!("no child branch {name}"))?;
    let out = b
        .get_basket(|r| decode_col(r, kind))
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    Ok(out)
}

/// Like [`col_vals`] but flattens the per-entry decodes into one value
/// vector.
fn col_values(tree: &oxyroot::ReaderTree, name: &str, kind: ColKind) -> Result<Vec<ColVal>> {
    Ok(col_vals(tree, name, kind)?.into_iter().flatten().collect())
}

/// `i32` column values (the `kSTLNode` count columns and the primitive
/// `kSTLMemberNode` columns).
pub(super) fn i32_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<i32>> {
    Ok(col_values(tree, name, ColKind::I32)?
        .into_iter()
        .map(|v| match v {
            ColVal::I32(v) => v,
            other => panic!("column {name} yielded {other:?}"),
        })
        .collect())
}

/// `f32` column values (the primitive / `[T; N]` `kSTLMemberNode`
/// columns).
pub(super) fn f32_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<f32>> {
    Ok(col_values(tree, name, ColKind::F32)?
        .into_iter()
        .map(|v| match v {
            ColVal::F32(v) => v,
            other => panic!("column {name} yielded {other:?}"),
        })
        .collect())
}

/// `String` column values (a `kSTLMemberNode` `String` column; each entry
/// basket slice carries its own `TStreamerSTLstring` block).
pub(super) fn str_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<String>> {
    Ok(col_values(tree, name, ColKind::Str)?
        .into_iter()
        .map(|v| match v {
            ColVal::Str(v) => v,
            other => panic!("column {name} yielded {other:?}"),
        })
        .collect())
}
