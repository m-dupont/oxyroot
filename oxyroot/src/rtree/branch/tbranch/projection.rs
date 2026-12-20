//! Multi-leaf projection schema and entry-payload decoding for a plain
//! [`TBranch`] (Lot H5): the `MultiLeafProjection` schema types and the
//! `extract_projected_leaf_entries` / `decode_count_value` /
//! `project_one_entry` decoding helpers, plus the `EmbeddedBasketRaw`
//! helper used to project basket payloads.
use crate::rtree::basket::Basket;

#[derive(Debug, Clone)]
pub(crate) enum MultiLeafFieldKind {
    FixedBytes,
    LeafC,
}

#[derive(Debug, Clone)]
pub(crate) struct MultiLeafSchemaEntry {
    pub(crate) kind: MultiLeafFieldKind,
    pub(crate) fixed_len: usize,
    pub(crate) etype: usize,
    pub(crate) unsigned: bool,
    pub(crate) count_leaf_idx: Option<usize>,
    pub(crate) is_count_source: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MultiLeafProjection {
    pub(crate) leaf_index: usize,
    pub(crate) schema: Vec<MultiLeafSchemaEntry>,
}

pub(crate) fn extract_dynamic_count_name(title: &str) -> Option<&str> {
    let open = title.find('[')?;
    let rest = &title[open + 1..];
    let close = rest.find(']')?;
    let inner = &rest[..close];
    if inner.is_empty() || inner.bytes().all(|b| b.is_ascii_digit()) {
        None
    } else {
        Some(inner)
    }
}

/// Lot H5: returns `None` (instead of panicking) on a count-leaf byte size
/// the schema cannot decode.
pub(crate) fn decode_count_value(slice: &[u8], unsigned: bool) -> Option<usize> {
    match slice {
        [b0] => {
            if unsigned {
                Some(*b0 as usize)
            } else {
                Some((*b0 as i8).max(0) as usize)
            }
        }
        [b0, b1] => {
            let arr = [*b0, *b1];
            if unsigned {
                Some(u16::from_be_bytes(arr) as usize)
            } else {
                Some(i16::from_be_bytes(arr).max(0) as usize)
            }
        }
        [b0, b1, b2, b3] => {
            let arr = [*b0, *b1, *b2, *b3];
            if unsigned {
                Some(u32::from_be_bytes(arr) as usize)
            } else {
                Some(i32::from_be_bytes(arr).max(0) as usize)
            }
        }
        [b0, b1, b2, b3, b4, b5, b6, b7] => {
            let arr = [*b0, *b1, *b2, *b3, *b4, *b5, *b6, *b7];
            if unsigned {
                Some(u64::from_be_bytes(arr) as usize)
            } else {
                Some(i64::from_be_bytes(arr).max(0) as usize)
            }
        }
        _ => {
            log::error!(
                ";decode_count_value: unsupported count leaf byte size: {}",
                slice.len()
            );
            None
        }
    }
}

/// Lot H5: returns `None` (instead of panicking on out-of-range slicing) when
/// the entry payload is truncated relative to the projection schema.
fn project_one_entry(
    entry: &[u8],
    proj: &MultiLeafProjection,
    full_row: bool,
) -> Option<(Vec<u8>, usize)> {
    let end_idx = if full_row {
        proj.schema.len()
    } else {
        proj.leaf_index + 1
    };
    let mut counts: Vec<Option<usize>> = vec![None; proj.schema.len()];
    let mut pos = 0usize;
    let mut target = Vec::new();

    for (i, field) in proj.schema[..end_idx].iter().enumerate() {
        match field.kind {
            MultiLeafFieldKind::LeafC => {
                let Some(&b0) = entry.get(pos) else {
                    log::error!(
                        ";project_one_entry: truncated entry at pos {pos} (len {})",
                        entry.len()
                    );
                    return None;
                };
                let (hdr_len, str_len) = if b0 == 255 {
                    let Some(bytes) = entry.get(pos + 1..pos + 5) else {
                        log::error!(
                            ";project_one_entry: truncated long-string header at pos {pos} (len {})",
                            entry.len()
                        );
                        return None;
                    };
                    (
                        5usize,
                        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize,
                    )
                } else {
                    (1usize, b0 as usize)
                };
                let Some(slice) = entry.get(pos..pos + hdr_len + str_len) else {
                    log::error!(
                        ";project_one_entry: truncated string payload at pos {pos} (len {})",
                        entry.len()
                    );
                    return None;
                };
                pos += hdr_len + str_len;
                if i == proj.leaf_index {
                    target = slice.to_vec();
                }
            }
            MultiLeafFieldKind::FixedBytes => {
                let elem_count = match field.count_leaf_idx {
                    Some(cidx) => {
                        // Lot H5: bounds-checked count lookup (the index is
                        // always < schema.len() == counts.len() by
                        // construction; the guard keeps malformed schemas
                        // non-panicking).
                        let Some(count) = counts.get(cidx).copied().flatten() else {
                            log::error!(
                                ";project_one_entry: missing count value at schema index {cidx}"
                            );
                            return None;
                        };
                        count * field.fixed_len
                    }
                    None => field.fixed_len,
                };
                let byte_len = elem_count * field.etype;
                let Some(slice) = entry.get(pos..pos + byte_len) else {
                    log::error!(
                        ";project_one_entry: truncated fixed-bytes payload at pos {pos} (len {})",
                        entry.len()
                    );
                    return None;
                };
                if field.is_count_source {
                    counts[i] = decode_count_value(slice, field.unsigned);
                }
                pos += byte_len;
                if i == proj.leaf_index {
                    target = slice.to_vec();
                }
            }
        }
    }

    Some((target, pos))
}

pub(crate) fn extract_projected_leaf_entries(
    raw: &[u8],
    n: i32,
    offsets: Option<&[i32]>,
    proj: &MultiLeafProjection,
) -> Vec<Vec<u8>> {
    if n <= 0 {
        return Vec::new();
    }
    let count = n as usize;
    let mut out = Vec::with_capacity(count);
    if let Some(offs) = offsets {
        for w in offs.windows(2).take(count) {
            // Lot H5: bounds-checked slicing; a corrupted offset window stops
            // the extraction instead of panicking.
            let (Some(start), Some(stop)) = (
                w.first().and_then(|v| usize::try_from(*v).ok()),
                w.get(1).and_then(|v| usize::try_from(*v).ok()),
            ) else {
                log::error!(";extract_projected_leaf_entries: negative basket offset");
                break;
            };
            let Some(entry) = raw.get(start..stop) else {
                log::error!(
                    ";extract_projected_leaf_entries: offset window [{start}..{stop}] out of range (raw len {})",
                    raw.len()
                );
                break;
            };
            match project_one_entry(entry, proj, false) {
                Some((val, _)) => out.push(val),
                None => break,
            }
        }
    } else {
        let mut cursor = 0usize;
        while out.len() < count {
            let Some(raw_rest) = raw.get(cursor..) else {
                log::error!(
                    ";extract_projected_leaf_entries: cursor {cursor} out of range (raw len {})",
                    raw.len()
                );
                break;
            };
            match project_one_entry(raw_rest, proj, true) {
                Some((val, consumed)) => {
                    cursor += consumed;
                    out.push(val);
                }
                None => break,
            }
        }
    }
    out
}

pub(crate) struct EmbeddedBasketRaw<'a> {
    pub(crate) n: i32,
    pub(crate) raw: &'a [u8],
    pub(crate) offsets: Option<Vec<i32>>,
}

pub(crate) fn embedded_basket_raw_and_offsets(b: &Basket) -> Option<EmbeddedBasketRaw<'_>> {
    if b.nev_buf() <= 0 {
        return None;
    }
    let key_len = b.key().key_len();
    let buf = b.key().buffer();
    if buf.len() < key_len as usize {
        return None;
    }
    let raw = &buf[key_len as usize..];
    let n = b.nev_buf() as usize;
    let offsets = if !b.offsets().is_empty() {
        let mut v: Vec<i32> = b.offsets().iter().map(|&o| o - key_len).collect();
        if v.len() == n {
            v.push(raw.len() as i32);
        } else if v.len() > n {
            v.truncate(n + 1);
            v[n] = raw.len() as i32;
        }
        Some(v)
    } else {
        None
    };
    Some(EmbeddedBasketRaw {
        n: b.nev_buf(),
        raw,
        offsets,
    })
}
