//! Zero-allocation-per-entry columnar batch views (`JaggedBatch<T>`,
//! `StringBatch`) and fixed-width batch iteration (`Branch::as_batch_iter`).
//!
//! These types mirror Apache Arrow's `ListArray` / `Utf8Array` memory layout:
//! a single contiguous value/byte buffer paired with a `u32` offset array of
//! length `num_entries + 1` (entry `i` occupies `offsets[i]..offsets[i + 1]`).

use crate::rbytes::UnmarshalerInto;
use crate::rbytes::rbuffer::RBuffer;
use crate::root::traits::Named;
use crate::rtree::branch::{Branch, BranchChunks, FixedSliceBasketIter};
use std::marker::PhantomData;

/// Contiguous batch of variable-length primitive entries (e.g. `Vec<f64>`),
/// matching Apache Arrow's `ListArray` layout.
///
/// Entry `i` corresponds to `&self.values[self.offsets[i] as usize..self.offsets[i + 1] as usize]`.
#[derive(Debug, Clone, PartialEq)]
pub struct JaggedBatch<T> {
    /// Entry boundary offsets of length `num_entries + 1`, starting at `0`.
    pub offsets: Vec<u32>,
    /// Flat contiguous storage of all decoded elements across the batch.
    pub values: Vec<T>,
}

impl<T> JaggedBatch<T> {
    /// Number of logical entries (rows) in this batch.
    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// Returns `true` if this batch contains no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return the element slice for entry `idx`, or `None` if out of bounds.
    #[inline]
    pub fn get(&self, idx: usize) -> Option<&[T]> {
        let start = *self.offsets.get(idx)? as usize;
        let end = *self.offsets.get(idx + 1)? as usize;
        self.values.get(start..end)
    }

    /// Iterate over all entries in this batch as borrowed slices.
    pub fn iter(&self) -> impl Iterator<Item = &[T]> + '_ {
        self.offsets
            .windows(2)
            .filter_map(|w| self.values.get(w[0] as usize..w[1] as usize))
    }
}

/// Contiguous batch of UTF-8 string entries (`String`, `TString`, `char*`),
/// matching Apache Arrow's `Utf8Array` layout.
///
/// Entry `i` corresponds to UTF-8 bytes `&self.bytes[self.offsets[i] as usize..self.offsets[i + 1] as usize]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringBatch {
    /// Byte boundary offsets of length `num_entries + 1`, starting at `0`.
    pub offsets: Vec<u32>,
    /// Flat contiguous storage of all validated UTF-8 bytes across the batch.
    pub bytes: Vec<u8>,
}

impl StringBatch {
    /// Number of logical string entries in this batch.
    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// Returns `true` if this batch contains no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return entry `idx` as `&str`, or `None` if out of bounds or invalid UTF-8.
    #[inline]
    pub fn get(&self, idx: usize) -> Option<&str> {
        let start = *self.offsets.get(idx)? as usize;
        let end = *self.offsets.get(idx + 1)? as usize;
        std::str::from_utf8(self.bytes.get(start..end)?).ok()
    }

    /// Iterate over all entries in this batch as borrowed `&str` slices.
    pub fn iter(&self) -> impl Iterator<Item = &str> + '_ {
        self.offsets.windows(2).filter_map(|w| {
            let slice = self.bytes.get(w[0] as usize..w[1] as usize)?;
            std::str::from_utf8(slice).ok()
        })
    }
}

/// Iterator producing [`JaggedBatch<T>`] batches from a `Vec<T>` branch where
/// `T` has a fixed big-endian wire width (`fixed_wire_size().is_some()`).
struct JaggedBasketIter<I, T> {
    chunks: I,
    batch_size: usize,
    pending: Option<PendingJagged>,
    _marker: PhantomData<fn() -> T>,
}

enum PendingJagged {
    Irregular {
        chunks: crate::rtree::branch::FlatChunks,
        idx: usize,
        header_bytes: i32,
    },
    Regular {
        buf: Vec<u8>,
        pos: i64,
        remaining: i32,
    },
}

impl<I, T> JaggedBasketIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    fn new(chunks: I, batch_size: usize) -> Self {
        Self {
            chunks,
            batch_size: batch_size.max(1),
            pending: None,
            _marker: PhantomData,
        }
    }

    fn decode_irregular_entry(
        entry_buf: &[u8],
        header_bytes: i32,
        elem_size: usize,
        values: &mut Vec<T>,
    ) -> crate::Result<()> {
        let skip = usize::try_from(header_bytes.max(0)).map_err(|_| {
            crate::Error::Format(format!("negative jagged header_bytes: {header_bytes}"))
        })?;
        let after_header = entry_buf.get(skip..).ok_or_else(|| {
            crate::Error::Format(format!(
                "jagged entry truncated: {} bytes < header_bytes {skip}",
                entry_buf.len()
            ))
        })?;
        let count_bytes = after_header.get(..4).ok_or_else(|| {
            crate::Error::Format("jagged entry truncated before 4-byte element count".to_string())
        })?;
        let count = i32::from_be_bytes([
            count_bytes[0],
            count_bytes[1],
            count_bytes[2],
            count_bytes[3],
        ]);
        if count < 0 {
            return Err(crate::Error::Format(format!(
                "negative jagged vector length: {count}"
            )));
        }
        let count_usize = count as usize;
        if count_usize == 0 {
            return Ok(());
        }
        let payload_len = count_usize.checked_mul(elem_size).ok_or_else(|| {
            crate::Error::Format("jagged vector byte length overflow".to_string())
        })?;
        let payload = after_header.get(4..4 + payload_len).ok_or_else(|| {
            crate::Error::Format(format!(
                "jagged entry truncated: need {payload_len} payload bytes, got {}",
                after_header.len().saturating_sub(4)
            ))
        })?;

        values.reserve(count_usize);
        for chunk in payload.chunks_exact(elem_size) {
            let val = T::decode_fixed(chunk).ok_or_else(|| {
                crate::Error::Format("failed to decode fixed-size jagged element".to_string())
            })?;
            values.push(val);
        }
        Ok(())
    }

    fn push_offset(offsets: &mut Vec<u32>, len: usize) -> crate::Result<()> {
        let off = u32::try_from(len).map_err(|_| {
            crate::Error::Format(format!("jagged batch offset overflows u32: {len}"))
        })?;
        offsets.push(off);
        Ok(())
    }
}

impl<I, T> Iterator for JaggedBasketIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    type Item = crate::Result<JaggedBatch<T>>;

    fn next(&mut self) -> Option<Self::Item> {
        let elem_size = match T::fixed_wire_size() {
            Some(s) if s > 0 => s,
            _ => {
                return Some(Err(crate::Error::Format(
                    "as_jagged_iter requires a non-zero fixed-wire-size element type".to_string(),
                )));
            }
        };

        let mut offsets = Vec::with_capacity(self.batch_size + 1);
        offsets.push(0);
        let mut values = Vec::new();
        let mut rows = 0usize;

        while rows < self.batch_size {
            if self.pending.is_none() {
                match self.chunks.next() {
                    Some(Ok(BranchChunks::IrregularSized((_n, flat, header_bytes)))) => {
                        if flat.is_empty() {
                            continue;
                        }
                        self.pending = Some(PendingJagged::Irregular {
                            chunks: flat,
                            idx: 0,
                            header_bytes,
                        });
                    }
                    Some(Ok(BranchChunks::RegularSized((n, _chunk_size, buf)))) => {
                        if n <= 0 {
                            continue;
                        }
                        self.pending = Some(PendingJagged::Regular {
                            buf,
                            pos: 0,
                            remaining: n,
                        });
                    }
                    Some(Err(e)) => {
                        if rows == 0 {
                            return Some(Err(e));
                        }
                        // Return collected rows first; next call ends or errors.
                        return Some(Ok(JaggedBatch { offsets, values }));
                    }
                    None => break,
                }
            }

            let mut exhausted = false;
            match self.pending.as_mut() {
                Some(PendingJagged::Irregular {
                    chunks,
                    idx,
                    header_bytes,
                }) => {
                    while rows < self.batch_size {
                        let Some(entry_buf) = chunks.get(*idx) else {
                            exhausted = true;
                            break;
                        };
                        *idx += 1;
                        if let Err(e) = Self::decode_irregular_entry(
                            entry_buf,
                            *header_bytes,
                            elem_size,
                            &mut values,
                        ) {
                            self.pending = None;
                            return Some(Err(e));
                        }
                        if let Err(e) = Self::push_offset(&mut offsets, values.len()) {
                            self.pending = None;
                            return Some(Err(e));
                        }
                        rows += 1;
                    }
                }
                Some(PendingJagged::Regular {
                    buf,
                    pos,
                    remaining,
                }) => {
                    while rows < self.batch_size && *remaining > 0 {
                        let step = {
                            let mut r = RBuffer::new(buf, 0);
                            r.set_pos(*pos);
                            let res = r.read_i32().and_then(|count| {
                                if count < 0 {
                                    return Err(crate::rbytes::Error::Format(format!(
                                        "negative jagged vector length: {count}"
                                    )));
                                }
                                let count_usize = count as usize;
                                values.reserve(count_usize);
                                for _ in 0..count_usize {
                                    values.push(T::unmarshal_into(&mut r)?);
                                }
                                Ok(())
                            });
                            (res, r.pos())
                        };
                        match step {
                            (Ok(()), new_pos) => {
                                *pos = new_pos;
                                *remaining -= 1;
                                if let Err(e) = Self::push_offset(&mut offsets, values.len()) {
                                    self.pending = None;
                                    return Some(Err(e));
                                }
                                rows += 1;
                            }
                            (Err(e), _) => {
                                self.pending = None;
                                return Some(Err(e));
                            }
                        }
                    }
                    if *remaining <= 0 {
                        exhausted = true;
                    }
                }
                None => {}
            }

            if exhausted {
                self.pending = None;
            }
        }

        if rows == 0 {
            None
        } else {
            Some(Ok(JaggedBatch { offsets, values }))
        }
    }
}

/// Iterator producing [`StringBatch`] batches from a `String`/`TString`/`char*` branch.
struct StringBasketIter<I> {
    chunks: I,
    batch_size: usize,
    pending: Option<PendingJagged>,
}

impl<I> StringBasketIter<I>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
{
    fn new(chunks: I, batch_size: usize) -> Self {
        Self {
            chunks,
            batch_size: batch_size.max(1),
            pending: None,
        }
    }

    fn decode_irregular_string(
        entry_buf: &[u8],
        header_bytes: i32,
        bytes: &mut Vec<u8>,
    ) -> crate::Result<()> {
        let skip = usize::try_from(header_bytes.max(0)).map_err(|_| {
            crate::Error::Format(format!("negative string header_bytes: {header_bytes}"))
        })?;
        let after_header = entry_buf.get(skip..).ok_or_else(|| {
            crate::Error::Format(format!(
                "string entry truncated: {} bytes < header_bytes {skip}",
                entry_buf.len()
            ))
        })?;
        let &tag = after_header.first().ok_or_else(|| {
            crate::Error::Format("string entry truncated before length prefix".to_string())
        })?;
        let (str_len, payload_start) = if tag == 255 {
            let len_bytes = after_header.get(1..5).ok_or_else(|| {
                crate::Error::Format("string entry truncated before u32 length".to_string())
            })?;
            let len = u32::from_be_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]);
            (len as usize, 5usize)
        } else {
            (tag as usize, 1usize)
        };
        let raw = after_header
            .get(payload_start..payload_start + str_len)
            .ok_or_else(|| {
                crate::Error::Format(format!(
                    "string entry truncated: need {str_len} bytes, got {}",
                    after_header.len().saturating_sub(payload_start)
                ))
            })?;
        std::str::from_utf8(raw)
            .map_err(|e| crate::Error::Format(format!("invalid UTF-8 string: {e}")))?;
        bytes.extend_from_slice(raw);
        Ok(())
    }

    fn push_offset(offsets: &mut Vec<u32>, len: usize) -> crate::Result<()> {
        let off = u32::try_from(len).map_err(|_| {
            crate::Error::Format(format!("string batch offset overflows u32: {len}"))
        })?;
        offsets.push(off);
        Ok(())
    }
}

impl<I> Iterator for StringBasketIter<I>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
{
    type Item = crate::Result<StringBatch>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut offsets = Vec::with_capacity(self.batch_size + 1);
        offsets.push(0);
        let mut bytes = Vec::new();
        let mut rows = 0usize;

        while rows < self.batch_size {
            if self.pending.is_none() {
                match self.chunks.next() {
                    Some(Ok(BranchChunks::IrregularSized((_n, flat, header_bytes)))) => {
                        if flat.is_empty() {
                            continue;
                        }
                        self.pending = Some(PendingJagged::Irregular {
                            chunks: flat,
                            idx: 0,
                            header_bytes,
                        });
                    }
                    Some(Ok(BranchChunks::RegularSized((n, _chunk_size, buf)))) => {
                        if n <= 0 {
                            continue;
                        }
                        self.pending = Some(PendingJagged::Regular {
                            buf,
                            pos: 0,
                            remaining: n,
                        });
                    }
                    Some(Err(e)) => {
                        if rows == 0 {
                            return Some(Err(e));
                        }
                        return Some(Ok(StringBatch { offsets, bytes }));
                    }
                    None => break,
                }
            }

            let mut exhausted = false;
            match self.pending.as_mut() {
                Some(PendingJagged::Irregular {
                    chunks,
                    idx,
                    header_bytes,
                }) => {
                    while rows < self.batch_size {
                        let Some(entry_buf) = chunks.get(*idx) else {
                            exhausted = true;
                            break;
                        };
                        *idx += 1;
                        if let Err(e) =
                            Self::decode_irregular_string(entry_buf, *header_bytes, &mut bytes)
                        {
                            self.pending = None;
                            return Some(Err(e));
                        }
                        if let Err(e) = Self::push_offset(&mut offsets, bytes.len()) {
                            self.pending = None;
                            return Some(Err(e));
                        }
                        rows += 1;
                    }
                }
                Some(PendingJagged::Regular {
                    buf,
                    pos,
                    remaining,
                }) => {
                    while rows < self.batch_size && *remaining > 0 {
                        let step = {
                            let mut r = RBuffer::new(buf, 0);
                            r.set_pos(*pos);
                            let res = r.read_string().map(|s| {
                                bytes.extend_from_slice(s.as_bytes());
                            });
                            (res, r.pos())
                        };
                        match step {
                            (Ok(()), new_pos) => {
                                *pos = new_pos;
                                *remaining -= 1;
                                if let Err(e) = Self::push_offset(&mut offsets, bytes.len()) {
                                    self.pending = None;
                                    return Some(Err(e));
                                }
                                rows += 1;
                            }
                            (Err(e), _) => {
                                self.pending = None;
                                return Some(Err(e));
                            }
                        }
                    }
                    if *remaining <= 0 {
                        exhausted = true;
                    }
                }
                None => {}
            }

            if exhausted {
                self.pending = None;
            }
        }

        if rows == 0 {
            None
        } else {
            Some(Ok(StringBatch { offsets, bytes }))
        }
    }
}

/// Batch iterator decoding fixed-wire-size elements (`f64`, `i32`, `[f64; 4]`,
/// ...) into contiguous `Vec<T>` chunks of up to `batch_size` entries.
struct FixedBatchIter<I, T> {
    inner: FixedSliceBasketIter<I, T>,
    batch_size: usize,
}

impl<I, T> FixedBatchIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    fn new(chunks: I, batch_size: usize) -> Self {
        Self {
            inner: FixedSliceBasketIter::new(chunks),
            batch_size: batch_size.max(1),
        }
    }
}

impl<I, T> Iterator for FixedBatchIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    type Item = crate::Result<Vec<T>>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut out = Vec::with_capacity(self.batch_size);
        let elem_size = T::fixed_wire_size()?;

        while out.len() < self.batch_size {
            if self.inner.remaining > 0 && self.inner.fallback.is_none() {
                let take = (self.batch_size - out.len()).min(self.inner.remaining as usize);
                let byte_len = take * elem_size;
                if let Some(slice) = self
                    .inner
                    .buf
                    .get(self.inner.offset..self.inner.offset + byte_len)
                {
                    let mut ok = true;
                    for chunk in slice.chunks_exact(elem_size) {
                        match T::decode_fixed(chunk) {
                            Some(v) => out.push(v),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        self.inner.offset += byte_len;
                        self.inner.remaining -= take as i32;
                        if self.inner.remaining == 0 {
                            self.inner.buf.clear();
                            self.inner.offset = 0;
                        }
                        continue;
                    }
                }
            }

            match self.inner.next() {
                Some(Ok(v)) => out.push(v),
                Some(Err(e)) => return Some(Err(e)),
                None => break,
            }
        }

        if out.is_empty() { None } else { Some(Ok(out)) }
    }
}

impl Branch {
    /// Stream a `Vec<T>` column (for fixed-wire-size `T`) as Arrow-compatible
    /// [`JaggedBatch<T>`] batches with zero heap allocations per entry.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Format`](crate::Error::Format) if `T` does not have a
    /// fixed wire size or if the branch has no file reader, and
    /// [`Error::TypeMismatch`](crate::Error::TypeMismatch) if `Vec<T>` is
    /// incompatible with the column's C++ type.
    pub fn as_jagged_iter<'a, T>(
        &'a self,
        batch_size: usize,
    ) -> crate::Result<impl Iterator<Item = crate::Result<JaggedBatch<T>>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        if T::fixed_wire_size().is_none() {
            return Err(crate::Error::Format(
                "Branch::as_jagged_iter requires a fixed-wire-size element type".to_string(),
            ));
        }
        self.check_item_type::<Vec<T>>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            return Err(crate::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )));
        }
        Ok(JaggedBasketIter::new(
            self.try_get_baskets_buffer(),
            batch_size,
        ))
    }

    /// Stream a `String` / `TString` / `char*` column as Arrow-compatible
    /// [`StringBatch`] batches with zero heap allocations per entry.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::Error::TypeMismatch) if the
    /// column is not a string type, or [`Error::Format`](crate::Error::Format)
    /// if the branch has no file reader.
    pub fn as_string_batch_iter<'a>(
        &'a self,
        batch_size: usize,
    ) -> crate::Result<impl Iterator<Item = crate::Result<StringBatch>> + 'a> {
        self.check_item_type::<String>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            return Err(crate::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )));
        }
        Ok(StringBasketIter::new(
            self.try_get_baskets_buffer(),
            batch_size,
        ))
    }

    /// Stream a fixed-wire-size column (`f64`, `i32`, `[f64; 4]`, `[[f64; 3]; 2]`, ...)
    /// as contiguous `Vec<T>` batches of up to `batch_size` entries, decoding
    /// directly from basket slices via `chunks_exact`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Format`](crate::Error::Format) if `T` does not have a
    /// fixed wire size or if the branch has no file reader, and
    /// [`Error::TypeMismatch`](crate::Error::TypeMismatch) if `T` is
    /// incompatible with the column's C++ type.
    pub fn as_batch_iter<'a, T>(
        &'a self,
        batch_size: usize,
    ) -> crate::Result<impl Iterator<Item = crate::Result<Vec<T>>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        if T::fixed_wire_size().is_none() {
            return Err(crate::Error::Format(
                "Branch::as_batch_iter requires a fixed-wire-size type".to_string(),
            ));
        }
        self.check_item_type::<T>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            return Err(crate::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )));
        }
        Ok(FixedBatchIter::new(
            self.try_get_baskets_buffer(),
            batch_size,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{JaggedBasketIter, StringBasketIter};
    use crate::rbytes::Unmarshaler;
    use crate::rtree::branch::{BranchChunks, FlatChunks};
    use crate::{Compression, RootFile, WriterTree};

    #[test]
    fn fixed_array_wire_size_and_decode_parity() {
        assert_eq!(<[f64; 4] as Unmarshaler>::fixed_wire_size(), Some(32));
        assert_eq!(<[[f32; 3]; 2] as Unmarshaler>::fixed_wire_size(), Some(24));

        let mut bytes = Vec::with_capacity(24);
        let expected: [[f32; 3]; 2] = [[1.0, -2.5, 3.25], [0.0, 42.0, -0.125]];
        for row in expected {
            for v in row {
                bytes.extend_from_slice(&v.to_be_bytes());
            }
        }
        assert_eq!(
            <[[f32; 3]; 2] as Unmarshaler>::decode_fixed(&bytes),
            Some(expected)
        );
        assert!(<[[f32; 3]; 2] as Unmarshaler>::decode_fixed(&bytes[..23]).is_none());
    }

    #[test]
    fn jagged_string_and_batch_iters_match_as_iter_parity() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_p3_jagged_batch_{}.root",
            std::process::id()
        ));

        let n = 5_000usize;
        let expected_vecs: Vec<Vec<f64>> = (0..n)
            .map(|i| (0..(i % 5)).map(|j| i as f64 + j as f64 * 0.25).collect())
            .collect();
        let expected_strings: Vec<String> = (0..n)
            .map(|i| match i % 4 {
                0 => String::new(),
                1 => format!("row_{i}"),
                2 => format!("héllo_{i}"),
                _ => "x".repeat(260),
            })
            .collect();
        let expected_arrs: Vec<[f64; 4]> = (0..n)
            .map(|i| [i as f64, i as f64 + 1.0, i as f64 + 2.0, i as f64 + 3.0])
            .collect();
        let expected_2d: Vec<[[f64; 3]; 2]> = (0..n)
            .map(|i| {
                [
                    [i as f64, i as f64 + 0.5, i as f64 + 1.0],
                    [i as f64 + 1.5, i as f64 + 2.0, i as f64 + 2.5],
                ]
            })
            .collect();

        {
            let mut file = RootFile::create_with_compression(&path, Compression::None)
                .expect("create fixture");
            let mut tree = WriterTree::new("t");
            tree.new_branch("v_vec", expected_vecs.iter().cloned());
            tree.new_branch("v_str", expected_strings.iter().cloned());
            tree.new_branch("v_arr", expected_arrs.iter().copied());
            tree.new_branch("v_mat", expected_2d.iter().copied());
            tree.write(&mut file).expect("write tree");
            file.close().expect("close file");
        }

        let mut file = RootFile::open(&path).expect("open fixture");
        let tree = file.get_tree("t").expect("get tree");

        // Jagged parity across small batch size (forces cross-basket batches).
        let mut got_vecs = Vec::with_capacity(n);
        for batch in tree
            .branch("v_vec")
            .expect("v_vec")
            .as_jagged_iter::<f64>(333)
            .expect("as_jagged_iter")
        {
            let b = batch.expect("jagged batch");
            for slice in b.iter() {
                got_vecs.push(slice.to_vec());
            }
        }
        assert_eq!(got_vecs, expected_vecs);

        // StringBatch parity (empty, ASCII, UTF-8, >255-byte prefix).
        let mut got_strings = Vec::with_capacity(n);
        for batch in tree
            .branch("v_str")
            .expect("v_str")
            .as_string_batch_iter(333)
            .expect("as_string_batch_iter")
        {
            let b = batch.expect("string batch");
            for s in b.iter() {
                got_strings.push(s.to_string());
            }
        }
        assert_eq!(got_strings, expected_strings);

        // Fixed array 1D batch parity.
        let mut got_arrs = Vec::with_capacity(n);
        for batch in tree
            .branch("v_arr")
            .expect("v_arr")
            .as_batch_iter::<[f64; 4]>(512)
            .expect("as_batch_iter [f64; 4]")
        {
            got_arrs.extend(batch.expect("arr batch"));
        }
        assert_eq!(got_arrs, expected_arrs);

        // Fixed array 2D fast-path parity (`WriterTree::new_branch` currently
        // flattens 2D titles to `double[6]`, so use `as_iter_unchecked`).
        let got_2d: Vec<[[f64; 3]; 2]> = tree
            .branch("v_mat")
            .expect("v_mat")
            .as_iter_unchecked::<[[f64; 3]; 2]>()
            .collect::<crate::Result<_>>()
            .expect("collect 2d");
        assert_eq!(got_2d, expected_2d);

        drop(tree);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn jagged_and_string_batch_reject_corrupt_entries() {
        // Negative vector length
        let neg = (-3i32).to_be_bytes().to_vec();
        let bad_vec = vec![Ok(BranchChunks::IrregularSized((
            1,
            FlatChunks::new(neg, vec![(0, 4)]),
            0,
        )))];
        let res = JaggedBasketIter::<_, i32>::new(bad_vec.into_iter(), 8)
            .next()
            .expect("one item");
        assert!(res.is_err());

        // Truncated vector payload (claims 2 i32s, provides 4 bytes)
        let mut trunc = 2i32.to_be_bytes().to_vec();
        trunc.extend_from_slice(&0i32.to_be_bytes());
        let len = trunc.len();
        let bad_vec = vec![Ok(BranchChunks::IrregularSized((
            1,
            FlatChunks::new(trunc, vec![(0, len)]),
            0,
        )))];
        let res = JaggedBasketIter::<_, i32>::new(bad_vec.into_iter(), 8)
            .next()
            .expect("one item");
        assert!(res.is_err());

        // Invalid UTF-8 string
        let bad_utf8 = vec![2u8, 0xFF, 0xFE];
        let bad_str = vec![Ok(BranchChunks::IrregularSized((
            1,
            FlatChunks::new(bad_utf8, vec![(0, 3)]),
            0,
        )))];
        let res = StringBasketIter::new(bad_str.into_iter(), 8)
            .next()
            .expect("one item");
        assert!(res.is_err());
    }
}
