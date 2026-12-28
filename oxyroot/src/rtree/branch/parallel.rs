//! Intra-branch parallel basket reading and decoding powered by `rayon`
//! (behind `feature = "parallel"`).
//!
//! Uses lock-free positional `ReadAt` (`pread` / `seek_read`) and the
//! thread-local Zstd codec pool so multiple rayon workers can read,
//! decompress, and decode disjoint basket sub-ranges concurrently while
//! preserving exact entry order.

use crate::rbytes::UnmarshalerInto;
use crate::root::traits::Named;
use crate::rtree::branch::{
    Branch, BranchChunks, FixedSliceBasketIter, StreamingBasketIter, select_basket_range,
};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::ops::Range;

/// Default wave size (number of baskets prefetched/decompressed in parallel
/// per rayon wave), scaled to the active rayon pool while keeping memory
/// bounded.
fn default_wave_baskets() -> usize {
    let threads = rayon::current_num_threads().max(1);
    (threads * 8).clamp(16, 128)
}

/// Partition `range` into up to `parts` contiguous non-empty sub-ranges.
fn partition_range(range: Range<usize>, parts: usize) -> Vec<Range<usize>> {
    let len = range.end.saturating_sub(range.start);
    if len == 0 {
        return Vec::new();
    }
    let chunks = parts.max(1).min(len);
    let base = len / chunks;
    let rem = len % chunks;
    let mut out = Vec::with_capacity(chunks);
    let mut cur = range.start;
    for i in 0..chunks {
        let size = base + usize::from(i < rem);
        let next = cur + size;
        out.push(cur..next);
        cur = next;
    }
    out
}

/// Streaming iterator that reads and decompresses on-disk baskets in bounded
/// parallel waves, preserving exact basket order and chaining embedded baskets
/// at the end when requested.
struct ParBasketChunksIter<'a> {
    branch: &'a Branch,
    next_basket: usize,
    end_basket: usize,
    wave_baskets: usize,
    include_embedded: bool,
    embedded_iter: Option<Box<dyn Iterator<Item = crate::Result<BranchChunks>> + 'a>>,
    buffer: VecDeque<crate::Result<BranchChunks>>,
    stopped: bool,
}

impl<'a> ParBasketChunksIter<'a> {
    fn new(branch: &'a Branch, on_disk: Range<usize>, include_embedded: bool) -> Self {
        Self {
            branch,
            next_basket: on_disk.start,
            end_basket: on_disk.end,
            wave_baskets: default_wave_baskets(),
            include_embedded,
            embedded_iter: None,
            buffer: VecDeque::new(),
            stopped: false,
        }
    }

    fn refill_wave(&mut self) {
        if self.next_basket >= self.end_basket {
            return;
        }
        let wave_end = self
            .next_basket
            .saturating_add(self.wave_baskets)
            .min(self.end_basket);
        let wave = self.next_basket..wave_end;
        self.next_basket = wave_end;

        let parts = rayon::current_num_threads().max(1) * 2;
        let sub_ranges = partition_range(wave, parts);
        let branch = self.branch;
        let batches: Vec<Vec<crate::Result<BranchChunks>>> = sub_ranges
            .into_par_iter()
            .map(|sub| branch.try_get_baskets_buffer_range(sub, false).collect())
            .collect();

        for batch in batches {
            for item in batch {
                let is_err = item.is_err();
                self.buffer.push_back(item);
                if is_err {
                    // Stop after the first error in logical basket order,
                    // matching `stop_after_err` semantics.
                    self.next_basket = self.end_basket;
                    self.include_embedded = false;
                    return;
                }
            }
        }
    }
}

impl<'a> Iterator for ParBasketChunksIter<'a> {
    type Item = crate::Result<BranchChunks>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stopped {
            return None;
        }
        loop {
            if let Some(item) = self.buffer.pop_front() {
                if item.is_err() {
                    self.stopped = true;
                }
                return Some(item);
            }
            if self.next_basket < self.end_basket {
                self.refill_wave();
                continue;
            }
            if self.include_embedded {
                let iter = self
                    .embedded_iter
                    .get_or_insert_with(|| self.branch.try_get_baskets_buffer_range(0..0, true));
                let item = iter.next();
                if matches!(item, Some(Err(_))) {
                    self.stopped = true;
                }
                return item;
            }
            return None;
        }
    }
}

/// Decode all chunks from a basket-range iterator into a contiguous `Vec<T>`.
fn decode_subrange_into_vec<T>(
    branch: &Branch,
    sub: Range<usize>,
    include_embedded: bool,
) -> crate::Result<Vec<T>>
where
    T: UnmarshalerInto<Item = T>,
{
    let chunks = branch.try_get_baskets_buffer_range(sub, include_embedded);
    if let Some(elem_size) = T::fixed_wire_size() {
        let mut out = Vec::new();
        for chunk in chunks {
            match chunk? {
                BranchChunks::RegularSized((n, cs, buf)) if n > 0 => {
                    let count = n as usize;
                    let needed = count.checked_mul(elem_size);
                    if let Some(len) = needed
                        && len <= buf.len()
                    {
                        out.reserve(count);
                        let mut ok = true;
                        for elem_bytes in buf[..len].chunks_exact(elem_size) {
                            match T::decode_fixed(elem_bytes) {
                                Some(v) => out.push(v),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            continue;
                        }
                    }
                    // Truncated or decode_fixed fallback: exact RBuffer semantics.
                    let single = std::iter::once(Ok(BranchChunks::RegularSized((n, cs, buf))));
                    for item in FixedSliceBasketIter::<_, T>::new(single) {
                        out.push(item?);
                    }
                }
                BranchChunks::RegularSized(_) => {}
                other => {
                    let single = std::iter::once(Ok(other));
                    for item in FixedSliceBasketIter::<_, T>::new(single) {
                        out.push(item?);
                    }
                }
            }
        }
        Ok(out)
    } else {
        let mut out = Vec::new();
        for item in StreamingBasketIter::new(chunks, |r| r.read_object_into::<T>()) {
            out.push(item?);
        }
        Ok(out)
    }
}

/// Parallel batch iterator that reads, decompresses, and decodes waves of
/// baskets concurrently on rayon workers, yielding ordered `Vec<T>` batches of
/// up to `batch_size` entries.
struct ParFixedBatchIter<'a, T> {
    branch: &'a Branch,
    next_basket: usize,
    end_basket: usize,
    wave_baskets: usize,
    include_embedded: bool,
    embedded_done: bool,
    batch_size: usize,
    pending: VecDeque<Vec<T>>,
    current: std::vec::IntoIter<T>,
    stopped: bool,
    _marker: PhantomData<fn() -> T>,
}

impl<'a, T> ParFixedBatchIter<'a, T>
where
    T: UnmarshalerInto<Item = T> + Send,
{
    fn new(
        branch: &'a Branch,
        on_disk: Range<usize>,
        include_embedded: bool,
        batch_size: usize,
    ) -> Self {
        Self {
            branch,
            next_basket: on_disk.start,
            end_basket: on_disk.end,
            wave_baskets: default_wave_baskets(),
            include_embedded,
            embedded_done: false,
            batch_size: batch_size.max(1),
            pending: VecDeque::new(),
            current: Vec::new().into_iter(),
            stopped: false,
            _marker: PhantomData,
        }
    }

    fn refill_wave(&mut self) -> crate::Result<()> {
        if self.next_basket < self.end_basket {
            let wave_end = self
                .next_basket
                .saturating_add(self.wave_baskets)
                .min(self.end_basket);
            let wave = self.next_basket..wave_end;
            self.next_basket = wave_end;

            let parts = rayon::current_num_threads().max(1) * 2;
            let sub_ranges = partition_range(wave, parts);
            let branch = self.branch;
            let decoded: Vec<crate::Result<Vec<T>>> = sub_ranges
                .into_par_iter()
                .map(|sub| decode_subrange_into_vec::<T>(branch, sub, false))
                .collect();

            for res in decoded {
                let v = res?;
                if !v.is_empty() {
                    self.pending.push_back(v);
                }
            }
            return Ok(());
        }

        if self.include_embedded && !self.embedded_done {
            self.embedded_done = true;
            let v = decode_subrange_into_vec::<T>(self.branch, 0..0, true)?;
            if !v.is_empty() {
                self.pending.push_back(v);
            }
        }
        Ok(())
    }
}

impl<'a, T> Iterator for ParFixedBatchIter<'a, T>
where
    T: UnmarshalerInto<Item = T> + Send,
{
    type Item = crate::Result<Vec<T>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stopped {
            return None;
        }

        loop {
            if self.current.len() == 0 {
                if let Some(next_vec) = self.pending.pop_front() {
                    if next_vec.len() <= self.batch_size {
                        // Zero-copy fast path: the whole decoded basket
                        // fits in one batch.
                        return Some(Ok(next_vec));
                    }
                    self.current = next_vec.into_iter();
                } else if self.next_basket < self.end_basket
                    || (self.include_embedded && !self.embedded_done)
                {
                    if let Err(e) = self.refill_wave() {
                        self.stopped = true;
                        return Some(Err(e));
                    }
                    continue;
                } else {
                    return None;
                }
            }

            let take = self.batch_size.min(self.current.len());
            let out: Vec<T> = self.current.by_ref().take(take).collect();
            return Some(Ok(out));
        }
    }
}

impl Branch {
    /// Create a fallible iterator over all entries of this column, reading and
    /// decompressing on-disk baskets in bounded parallel waves via `rayon`
    /// while strictly preserving entry order.
    ///
    /// Falls back transparently to sequential iteration for branches without
    /// their own baskets (zipped parent branches).
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::Error::TypeMismatch) if `T` is
    /// incompatible with the column's C++ type.
    pub fn as_par_iter<'a, T>(
        &'a self,
    ) -> crate::Result<impl Iterator<Item = crate::Result<T>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.check_item_type::<T>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            let err: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
                Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                    "branch `{}` has no file reader",
                    tbranch.name()
                )))));
            return Ok(err);
        }

        let n_on_disk = tbranch.basket_seek.len().min(tbranch.basket_bytes.len());
        let has_own_baskets = n_on_disk > 0 || !tbranch.baskets.is_empty();
        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            return Ok(self.try_get_basket(|r| r.read_object_into::<T>()));
        }

        let chunks = ParBasketChunksIter::new(self, 0..n_on_disk, !tbranch.baskets.is_empty());
        let iter: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
            if T::fixed_wire_size().is_some() {
                Box::new(FixedSliceBasketIter::<_, T>::new(chunks))
            } else {
                Box::new(StreamingBasketIter::new(chunks, |r| {
                    r.read_object_into::<T>()
                }))
            };
        Ok(iter)
    }

    /// Parallel counterpart of [`Branch::as_iter_range`]: reads and decompresses
    /// only the baskets overlapping `range` (`start..end`) in parallel waves
    /// via `rayon`, preserving exact entry order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::Error::TypeMismatch) if `T` is
    /// incompatible with the column's C++ type.
    pub fn as_par_iter_range<'a, T>(
        &'a self,
        range: Range<u64>,
    ) -> crate::Result<impl Iterator<Item = crate::Result<T>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + 'a,
    {
        self.check_item_type::<T>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            let err: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
                Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                    "branch `{}` has no file reader",
                    tbranch.name()
                )))));
            return Ok(err);
        }

        let sel = select_basket_range(
            tbranch.basket_seek.len().min(tbranch.basket_bytes.len()),
            &tbranch.basket_entry,
            !tbranch.baskets.is_empty(),
            tbranch.entries(),
            range.start,
            range.end,
        );
        if sel.take_entries == 0 {
            let empty: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
                Box::new(std::iter::empty());
            return Ok(empty);
        }

        let has_own_baskets = !tbranch.basket_seek.is_empty()
            || !tbranch.basket_bytes.is_empty()
            || !tbranch.baskets.is_empty();
        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            let iter = self
                .try_get_basket(|r| r.read_object_into::<T>())
                .skip(range.start as usize)
                .take(sel.take_entries as usize);
            return Ok(Box::new(iter));
        }

        let chunks = ParBasketChunksIter::new(self, sel.on_disk, sel.include_embedded);
        let base: Box<dyn Iterator<Item = crate::Result<T>> + 'a> =
            if T::fixed_wire_size().is_some() {
                Box::new(FixedSliceBasketIter::<_, T>::new(chunks))
            } else {
                Box::new(StreamingBasketIter::new(chunks, |r| {
                    r.read_object_into::<T>()
                }))
            };
        Ok(Box::new(
            base.skip(sel.skip_entries as usize)
                .take(sel.take_entries as usize),
        ))
    }

    /// Parallel batch iterator: reads, decompresses, and decodes waves of
    /// baskets concurrently on rayon workers, yielding ordered `Vec<T>` batches
    /// of up to `batch_size` entries.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::Error::TypeMismatch) if `T` is
    /// incompatible with the column's C++ type, or [`Error::Format`](crate::Error::Format)
    /// if the branch has no file reader.
    pub fn as_par_batch_iter<'a, T>(
        &'a self,
        batch_size: usize,
    ) -> crate::Result<impl Iterator<Item = crate::Result<Vec<T>>> + 'a>
    where
        T: UnmarshalerInto<Item = T> + Send + 'a,
    {
        self.check_item_type::<T>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            return Err(crate::error::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )));
        }
        let n_on_disk = tbranch.basket_seek.len().min(tbranch.basket_bytes.len());
        Ok(ParFixedBatchIter::new(
            self,
            0..n_on_disk,
            !tbranch.baskets.is_empty(),
            batch_size,
        ))
    }

    /// Materialize the entire column into a `Vec<T>` in parallel across rayon
    /// workers (parallel I/O, decompression, and decoding), preserving exact
    /// entry order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TypeMismatch`](crate::Error::TypeMismatch) if `T` is
    /// incompatible with the column's C++ type, or propagates any basket I/O,
    /// decompression, or decode error.
    pub fn par_collect<T>(&self) -> crate::Result<Vec<T>>
    where
        T: UnmarshalerInto<Item = T> + Send,
    {
        self.check_item_type::<T>()?;
        let tbranch = match self {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        };
        if tbranch.reader().is_none() {
            return Err(crate::error::Error::Format(format!(
                "branch `{}` has no file reader",
                tbranch.name()
            )));
        }

        let n_on_disk = tbranch.basket_seek.len().min(tbranch.basket_bytes.len());
        let has_own_baskets = n_on_disk > 0 || !tbranch.baskets.is_empty();
        if !tbranch.branches().is_empty() && tbranch.leaves.len() <= 1 && !has_own_baskets {
            return self.try_get_basket(|r| r.read_object_into::<T>()).collect();
        }

        let parts = (rayon::current_num_threads().max(1) * 4).min(n_on_disk.max(1));
        let sub_ranges = partition_range(0..n_on_disk, parts);
        let decoded_parts: Vec<crate::Result<Vec<T>>> = sub_ranges
            .into_par_iter()
            .map(|sub| decode_subrange_into_vec::<T>(self, sub, false))
            .collect();

        let mut chunks: Vec<Vec<T>> = Vec::with_capacity(decoded_parts.len() + 1);
        let mut total_len = 0usize;
        for part in decoded_parts {
            let v = part?;
            total_len += v.len();
            chunks.push(v);
        }
        if !tbranch.baskets.is_empty() {
            let emb = decode_subrange_into_vec::<T>(self, 0..0, true)?;
            total_len += emb.len();
            chunks.push(emb);
        }

        let mut out = Vec::with_capacity(total_len);
        for chunk in chunks {
            out.extend(chunk);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Compression, RootFile, WriterTree};

    /// Collect `as_par_batch_iter` batches for an `f64` branch, preserving the
    /// exact sequence of `Vec<f64>` batches (lengths and contents).
    fn par_batches(
        tree: &crate::ReaderTree,
        branch_name: &str,
        batch_size: usize,
    ) -> Vec<Vec<f64>> {
        tree.branch(branch_name)
            .expect("branch")
            .as_par_batch_iter::<f64>(batch_size)
            .expect("as_par_batch_iter")
            .map(|batch| batch.expect("batch"))
            .collect()
    }

    /// Write an uncompressed `f64` tree with a single branch of `n` entries
    /// (`i as f64 * 0.5 + 1.25`) using the given on-disk basket size, and
    /// return the file path plus the expected values.
    fn write_f64_fixture(tag: &str, n: usize, basket_size: i32) -> (std::path::PathBuf, Vec<f64>) {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_par_batch_{tag}_{}.root",
            std::process::id()
        ));
        let expected: Vec<f64> = (0..n).map(|i| i as f64 * 0.5 + 1.25).collect();
        {
            let mut file =
                RootFile::create_with_compression(&path, Compression::None).expect("create");
            let mut tree = WriterTree::new("t");
            tree.new_branch_with_basket_size("v", expected.iter().copied(), basket_size);
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        }
        (path, expected)
    }

    /// A single large basket split into many batches: exact element ordering
    /// and exact batch lengths, including the final partial batch. A 1 MiB
    /// basket holds the whole 100_000-entry branch (800 KiB), so `refill_wave`
    /// decodes exactly one chunk and `batch_size = 1024` forces multiple
    /// `IntoIter` chunks per decoded basket.
    #[test]
    fn par_batch_iter_splits_large_basket_with_exact_lengths() {
        const N: usize = 100_000;
        const BATCH: usize = 1024;
        let (path, expected) = write_f64_fixture("large", N, 1024 * 1024);

        let mut file = RootFile::open(&path).expect("open");
        let tree = file.get_tree("t").expect("tree");
        let batches = par_batches(&tree, "v", BATCH);

        assert!(!batches.is_empty());
        for (idx, batch) in batches.iter().enumerate() {
            let expected_len = BATCH.min(N - idx * BATCH);
            assert_eq!(batch.len(), expected_len, "batch {idx} length");
            assert_eq!(
                batch.as_slice(),
                &expected[idx * BATCH..idx * BATCH + expected_len],
                "batch {idx} contents"
            );
        }
        assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), N);

        drop(tree);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    /// Batches must never be coalesced across decoded-basket boundaries: with
    /// tiny baskets (~12 entries each at `MIN_BASKET_SIZE`) and a `batch_size`
    /// larger than any basket, every batch is exactly one decoded chunk, so
    /// every batch is shorter than `batch_size` and the concatenation still
    /// reproduces the input order exactly.
    #[test]
    fn par_batch_iter_never_coalesces_across_baskets() {
        const N: usize = 5_000;
        const BATCH: usize = 1024;
        let (path, expected) = write_f64_fixture("tiny_baskets", N, 100);

        let mut file = RootFile::open(&path).expect("open");
        let tree = file.get_tree("t").expect("tree");
        let batches = par_batches(&tree, "v", BATCH);

        assert!(batches.len() > 1, "expected multiple decoded baskets");
        for batch in &batches {
            assert!(
                batch.len() < BATCH,
                "batch of {} entries should not reach batch_size {}",
                batch.len(),
                BATCH
            );
        }
        let flattened: Vec<f64> = batches.into_iter().flatten().collect();
        assert_eq!(flattened, expected);

        drop(tree);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    /// Exact-multiple basket size: `N == 3 * batch_size` yields exactly three
    /// full batches (no spurious empty trailing batch). Uses a basket size
    /// large enough to hold the whole branch in one decoded chunk.
    #[test]
    fn par_batch_iter_exact_multiple_has_no_trailing_empty_batch() {
        const BATCH: usize = 1_000;
        const N: usize = 3 * BATCH;
        let (path, expected) = write_f64_fixture("exact_multiple", N, 1024 * 1024);

        let mut file = RootFile::open(&path).expect("open");
        let tree = file.get_tree("t").expect("tree");
        let batches = par_batches(&tree, "v", BATCH);

        assert_eq!(batches.len(), 3, "expected exactly three full batches");
        for (idx, batch) in batches.iter().enumerate() {
            assert_eq!(batch.len(), BATCH, "batch {idx} length");
            assert_eq!(
                batch.as_slice(),
                &expected[idx * BATCH..(idx + 1) * BATCH],
                "batch {idx} contents"
            );
        }

        drop(tree);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    /// A basket smaller than `batch_size` is returned as a single batch, and
    /// `batch_size == 0` behaves as `batch_size == 1` (clamped in `new`).
    #[test]
    fn par_batch_iter_small_basket_and_zero_batch_size() {
        const N: usize = 37;
        let (path, expected) = write_f64_fixture("small", N, 32 * 1024);

        let mut file = RootFile::open(&path).expect("open");
        let tree = file.get_tree("t").expect("tree");

        let batches = par_batches(&tree, "v", 1_000);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0], expected);

        let ones = par_batches(&tree, "v", 0);
        assert_eq!(ones.len(), N);
        for (idx, batch) in ones.iter().enumerate() {
            assert_eq!(batch.len(), 1, "batch {idx} length for batch_size 0");
            assert_eq!(batch[0], expected[idx]);
        }

        drop(tree);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn parallel_iters_and_collect_match_sequential_parity() {
        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_d1_parallel_{}.root",
            std::process::id()
        ));

        const N: usize = 60_000;
        let expected_f64: Vec<f64> = (0..N).map(|i| i as f64 * 0.5 + 1.25).collect();
        let expected_arr: Vec<[f64; 4]> = (0..10_000)
            .map(|i| [i as f64, i as f64 + 1.0, i as f64 + 2.0, i as f64 + 3.0])
            .collect();
        let expected_vec: Vec<Vec<i32>> = (0..10_000)
            .map(|i| (0..(i % 4)).map(|j| i * 3 + j).collect())
            .collect();
        let expected_str: Vec<String> = (0..10_000).map(|i| format!("evt_{i}")).collect();

        {
            let mut file = RootFile::create_with_compression(&path, Compression::Zstd(3))
                .expect("create zstd fixture");
            let mut tree = WriterTree::new("t");
            tree.new_branch("v_f64", expected_f64.iter().copied());
            tree.new_branch("v_arr", expected_arr.iter().copied());
            tree.new_branch("v_vec", expected_vec.iter().cloned());
            tree.new_branch("v_str", expected_str.iter().cloned());
            tree.write(&mut file).expect("write tree");
            file.close().expect("close file");
        }

        let mut file = RootFile::open(&path).expect("open fixture");
        let tree = file.get_tree("t").expect("get tree");

        // 1. as_par_iter on compressed f64 (spans many baskets)
        let got_par_f64: Vec<f64> = tree
            .branch("v_f64")
            .expect("v_f64")
            .as_par_iter::<f64>()
            .expect("as_par_iter f64")
            .collect::<crate::Result<_>>()
            .expect("collect par f64");
        assert_eq!(got_par_f64, expected_f64);

        // 2. as_par_iter_range (middle slice crossing baskets)
        let got_range: Vec<f64> = tree
            .branch("v_f64")
            .expect("v_f64")
            .as_par_iter_range::<f64>(12_345..45_678)
            .expect("as_par_iter_range")
            .collect::<crate::Result<_>>()
            .expect("collect par range");
        assert_eq!(got_range, &expected_f64[12_345..45_678]);

        // 3. as_par_batch_iter
        let mut got_batch = Vec::with_capacity(N);
        for batch in tree
            .branch("v_f64")
            .expect("v_f64")
            .as_par_batch_iter::<f64>(4096)
            .expect("as_par_batch_iter")
        {
            got_batch.extend(batch.expect("batch"));
        }
        assert_eq!(got_batch, expected_f64);

        // 4. par_collect on f64, [f64; 4], Vec<i32>, String
        assert_eq!(
            tree.branch("v_f64")
                .expect("v_f64")
                .par_collect::<f64>()
                .expect("par_collect f64"),
            expected_f64
        );
        assert_eq!(
            tree.branch("v_arr")
                .expect("v_arr")
                .par_collect::<[f64; 4]>()
                .expect("par_collect arr"),
            expected_arr
        );
        assert_eq!(
            tree.branch("v_vec")
                .expect("v_vec")
                .par_collect::<Vec<i32>>()
                .expect("par_collect vec"),
            expected_vec
        );
        assert_eq!(
            tree.branch("v_str")
                .expect("v_str")
                .par_collect::<String>()
                .expect("par_collect str"),
            expected_str
        );

        drop(tree);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }
}
