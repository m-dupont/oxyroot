/// Contiguous per-entry buffer for `IrregularSized` baskets: one shared
/// `data` buffer plus a `(start, end)` range per entry, avoiding the
/// per-entry `Vec<u8>` allocation and `memcpy` of a `Vec<Vec<u8>>`.
///
/// All slicing goes through [`FlatChunks::get`], which is bounds-checked and
/// never panics on empty, zero-length or out-of-bounds ranges.
#[derive(Debug, Default)]
pub(crate) struct FlatChunks {
    data: Vec<u8>,
    ranges: Vec<(usize, usize)>,
}

impl FlatChunks {
    #[inline]
    pub(crate) fn new(data: Vec<u8>, ranges: Vec<(usize, usize)>) -> Self {
        Self { data, ranges }
    }

    #[inline]
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    /// Borrow entry `idx` as a slice, or `None` when `idx` is out of bounds
    /// or the stored range is invalid (start > end, end > data.len()).
    #[inline]
    pub(crate) fn get(&self, idx: usize) -> Option<&[u8]> {
        let &(start, end) = self.ranges.get(idx)?;
        self.data.get(start..end)
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.ranges.len()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

pub(crate) enum BranchChunks {
    RegularSized((i32, i32, Vec<u8>)),
    IrregularSized((i32, FlatChunks, i32)), // _,_, header_bytes
}
