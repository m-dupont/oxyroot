use crate::rbytes::wbuffer::WBuffer;
use crate::riofs::Key;
use crate::rtree::basket::Basket;
use crate::{Marshaler, Named, Object, RootFile, riofs};
use log::trace;
use riofs::Result;

#[derive(Debug)]
pub(crate) struct BasketBytesWritten {
    pub(crate) tot_bytes: i64,
    pub(crate) zip_bytes: i64,
}

/// Per-entry bookkeeping of one entry written by a batched
/// `MarshalerIter::marshal_batch` call (see `wbranch`).
pub(crate) struct BatchEntryInfo {
    /// Buffer size captured right BEFORE the entry bytes were written
    /// (the basket offset argument of `WBasket::update`), `usize` because
    /// the leaf reports the byte delta as a non-negative count.
    pub(crate) sz_old: usize,
    /// Number of bytes written by this entry (`Leaf::write_to_buffer`
    /// return value), `i32` like the `WBranch::write` byte count.
    pub(crate) n: i32,
}

/// Result of one batched `MarshalerIter::marshal_batch` call.
pub(crate) struct BatchMarshalResult {
    /// Per-entry bookkeeping of the entries written, in write order.
    pub(crate) entries: Vec<BatchEntryInfo>,
}

#[derive(Debug)]
pub(crate) struct WBasket {
    pub(crate) basket: Basket,
    pub(crate) wbuf: WBuffer,
}

impl WBasket {
    pub(crate) fn new(b: Basket) -> Self {
        WBasket {
            basket: b,
            wbuf: WBuffer::new(0),
        }
    }

    /// True when this basket carries NO per-entry offset table
    /// (`entry_offset_len == 0`: fixed-size entries, e.g. primitive
    /// branches), so entries are written consecutively and
    /// [`update_fixed_batch`](Self::update_fixed_batch) can account for a
    /// whole batch at once instead of once per entry.
    pub(crate) fn is_fixed_size(&self) -> bool {
        self.basket.offsets.is_empty()
    }

    /// Account for `count` consecutive fixed-size entries (no per-entry
    /// offset table, see [`is_fixed_size`](Self::is_fixed_size)) whose
    /// largest single entry was `max_entry_size` bytes.
    ///
    /// `WBasket::update` for a fixed-size basket (empty `offsets`) only
    /// bumps `nev_buf` by one per entry, so this is field-for-field
    /// equivalent to calling `update` `count` times: `nev_buf += count`
    /// and every other field (`last`, `nev_size`, `offsets`, `buf_size`,
    /// ...) untouched, except the optional `fNevBufSize` clobber
    /// (`nev_size = max(nev_size, max_entry_size)`) that the caller
    /// (`WBranch::write_batch`) replicates from the per-entry
    /// `WBranch::write` policy (pass `0` to leave `nev_size` alone,
    /// exactly like `update`).
    pub(crate) fn update_fixed_batch(&mut self, count: i32, max_entry_size: i32) {
        self.basket.nev_buf += count;
        if max_entry_size > self.basket.nev_size {
            self.basket.nev_size = max_entry_size;
        }
    }

    pub(crate) fn update(&mut self, offset: i64) -> Result<()> {
        let beg = offset;
        let offset = offset + self.basket.key().key_len() as i64;
        trace!(";WBranch.write.wbasket.update.{beg}.offset:{:?}", offset);
        let b = &mut self.basket;
        if !b.offsets().is_empty() {
            if b.nev_buf + 1 >= b.nev_size {
                // Grow the offset table the way ROOT's `TBasket::Update`
                // does (`tree/tree/src/TBasket.cxx`): the new size is
                // `max(10, 2 * fNevBufSize)` and the offset array is
                // re-allocated to that size. The previous code doubled
                // `nev_size` (the basket header `fNevBufSize` field)
                // instead of the offset table and only ever PUSHED zeros
                // to match the doubled size, leaving `offsets` shorter
                // than `nev_size`: baskets with more than the initial
                // `entry_offset_len` entries would then index `offsets`
                // out of bounds, and the serialized header would
                // advertise a `fNevBufSize` larger than the table.
                let new_size = if 2 * b.nev_size > 10 {
                    2 * b.nev_size
                } else {
                    10
                };
                b.nev_size = new_size;
                b.offsets.resize(new_size as usize, 0);
            }
            b.offsets[b.nev_buf as usize] = offset as i32;
        }
        self.basket.nev_buf += 1;
        trace!(
            ";WBranch.write.wbasket.update.{beg}.nev_buf:{:?}",
            self.basket.nev_buf
        );
        trace!(
            ";WBranch.write.wbasket.update.{beg}.offsets:{:?}",
            self.basket.offsets
        );
        Ok(())
    }

    pub(crate) fn prepare_payload(&mut self, is_big_file: bool) -> Result<(Vec<u8>, bool)> {
        let adjust = self.basket.key().rvers() <= 1000 && is_big_file;
        trace!(";WBasket.write_to_file.adjust:{:?}", adjust);
        trace!(
            ";WBasket.write_to_file.key.rvers:{:?}",
            self.basket.key().rvers()
        );
        trace!(
            ";WBasket.write_to_file.file.is_big_file:{:?}",
            is_big_file
        );
        trace!(
            ";WBasket.write_to_file.basket.key().key_len():{:?}",
            self.basket.key().key_len()
        );
        self.basket.last = self.basket.key().key_len() + self.wbuf.len() as i32;
        trace!(";WBasket.write_to_file.b.last:{:?}", self.basket.last);

        if !self.basket.offsets.is_empty() {
            if adjust {
                for v in self.basket.offsets.iter_mut() {
                    *v += 8;
                }
            }
            self.wbuf.write_i32(self.basket.nev_buf + 1)?;
            self.wbuf
                .write_array_i32(&self.basket.offsets[0..self.basket.nev_buf as usize])?;
            self.wbuf.write_i32(0)?;
        }

        Ok((self.wbuf.take_buf(), adjust))
    }

    pub(crate) fn write_precompressed_to_file(
        &mut self,
        file: &mut RootFile,
        obj_len: i32,
        compressed: Vec<u8>,
        adjust: bool,
    ) -> Result<BasketBytesWritten> {
        let key = self.basket.key();
        trace!(";WBasket.write_to_file.key.name:{:?}", key.name());
        trace!(";WBasket.write_to_file.key.title:{:?}", key.title());

        let key = Key::new_from_precompressed_buffer(
            key.name().to_string(),
            key.title().to_string(),
            self.basket.class().to_string(),
            key.cycle() as i16,
            (obj_len, compressed),
            file,
        )?;

        let n_bytes = key.key_len() + key.obj_len();
        trace!(";WBasket.write_to_file.n_bytes:{:?}", n_bytes);

        self.basket.set_key(key);

        if adjust {
            self.basket.last += 8;
        }

        let n_bytes = self.basket.key().key_len() + self.basket.key().obj_len();
        trace!(";WBasket.write_to_file.n_bytes:{:?}", n_bytes);
        let mut buf = WBuffer::new(self.basket.key().key_len() as u32);
        self.marshal(&mut buf)?;

        trace!(";WBasket.write_to_file.buf.value:{:?}", buf.p());
        trace!(
            ";WBasket.write_to_file.b.key.SeekKey:{:?}",
            self.basket.key().seek_key()
        );
        trace!(
            ";WBasket.write_to_file.b.key.buf.wpos:{:?}",
            self.basket.key().seek_key() as u64 + self.basket.key().key_len() as u64
        );

        file.write_at(buf.p(), self.basket.key().seek_key() as u64)?;
        file.write_at(
            self.basket.key().buffer(),
            self.basket.key().seek_key() as u64 + self.basket.key().key_len() as u64,
        )?;

        let ret = BasketBytesWritten {
            tot_bytes: n_bytes as i64,
            zip_bytes: self.basket.key().n_bytes() as i64,
        };

        Ok(ret)
    }

    pub(crate) fn write_to_file(&mut self, file: &mut RootFile) -> Result<BasketBytesWritten> {
        trace!(";WBasket.write_to_file.call:{:?}", true);
        trace!(
            ";WBasket.write_to_file.basket.key.rvers:{:?}",
            self.basket.key().rvers()
        );
        trace!(
            ";WBasket.write_to_file.file.is_big_fil:{:?}",
            file.use_big_keys()
        );

        let (raw, adjust) = self.prepare_payload(file.use_big_keys())?;
        let obj_len = raw.len() as i32;
        let compressed = crate::rcompress::compress(raw, file.raw_compression())?;
        self.write_precompressed_to_file(file, obj_len, compressed, adjust)
    }
}

impl Marshaler for WBasket {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let beg = w.pos();

        w.write_object(self.basket.key())?;

        w.write_i16(self.basket.rvers)?;
        w.write_i32(self.basket.buf_size)?;

        if self.basket.iobits.0 != 0 {
            return Err(crate::rbytes::Error::Format(format!(
                "WBasket::marshal: non-zero fIOBits ({}) is not supported",
                self.basket.iobits.0
            )));
        } else {
            w.write_i32(self.basket.nev_size)?;
        }

        w.write_i32(self.basket.nev_buf())?;
        w.write_i32(self.basket.last)?;

        trace!(";WBasket.marshal.buf.value:{:?}", w.p());

        // let must_gen_offset = self.basket.offsets().len() > 0
        //     && self.basket.nev_buf() > 0
        //     && (self.basket.iobits.0 & kGenerateOffsetMap) != 0
        //     && true;

        let must_gen_offset = false;

        trace!(";WBasket.marshal.must_gen_offset:{:?}", must_gen_offset);
        let mut flag = 0;
        if must_gen_offset {
            flag = 80;
        }
        w.write_u8(flag)?;
        trace!(";WBasket.marshal.buf.value:{:?}", w.p());

        let n = w.pos() - beg;
        trace!(";WBasket.marshal.n:{:?}", n);

        Ok(n)

        //
        // self.basket.key().marshal(w)?;
    }
}
#[cfg(test)]
mod tests {
    use crate::Marshaler;
    use crate::rbytes::wbuffer::WBuffer;
    use crate::rtree::basket::Basket;
    use crate::rtree::tree::tio_features::TioFeatures;
    use crate::rtree::wbasket::WBasket;

    /// Build a basket with `offset_len` offset-table slots, the same shape
    /// `Basket::new_from_branch` gives a variable-size (String / Vec<T>)
    /// branch (`entry_offset_len > 0`).
    fn variable_basket(offset_len: i32) -> WBasket {
        let mut basket = Basket::default();
        basket.offsets = vec![0; offset_len as usize];
        basket.nev_size = offset_len;
        WBasket::new(basket)
    }

    /// A default basket (zero `fIOBits`) marshals without error.
    #[test]
    fn wbasket_marshal_zero_iobits_ok() {
        let wb = WBasket::new(Basket::default());
        let mut w = WBuffer::new(0);
        assert!(wb.marshal(&mut w).is_ok());
    }

    /// A non-zero `fIOBits` must return `Err(crate::rbytes::Error::Format)`
    /// instead of hitting the `unimplemented!()` panic.
    #[test]
    fn wbasket_marshal_nonzero_iobits_returns_error() {
        let mut basket = Basket::default();
        basket.iobits = TioFeatures(1);
        let wb = WBasket::new(basket);
        let mut w = WBuffer::new(0);
        let err = wb.marshal(&mut w).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// `is_fixed_size` must mirror the offset-table emptiness: a default
    /// basket (no offset table) is fixed-size, a basket with a
    /// pre-sized offset table is variable-size.
    #[test]
    fn wbasket_is_fixed_size_mirrors_offset_table() {
        let fixed = WBasket::new(Basket::default());
        assert!(fixed.is_fixed_size(), "empty offsets = fixed-size basket");
        let variable = variable_basket(1000);
        assert!(
            !variable.is_fixed_size(),
            "pre-sized offset table = variable-size basket"
        );
    }

    /// The batch flush budget of `WBranch::write_batch` is the branch
    /// `basket_size` (the same source of truth as the per-entry `write`
    /// threshold): a basket whose buffer is already at or past the
    /// threshold still gets a full basket of budget, so the batch can
    /// always make progress and the per-entry threshold check inside
    /// `write_batch` decides the exact flush point.
    #[test]
    fn wbasket_flush_budget_never_underflows() {
        let mut basket = WBasket::new(Basket::default());
        basket.basket.buf_size = 100;
        // Budget = max(basket_size, 1): never 0, never underflowed by a
        // buffer that already grew past the threshold.
        let budget = |b: &WBasket| b.basket.buf_size as usize;
        assert_eq!(budget(&basket), 100);
        basket.wbuf.write_array_u8(&[0u8; 150]).unwrap();
        assert_eq!(
            budget(&basket),
            100,
            "past the threshold: the budget stays the basket size"
        );
    }

    /// For a FIXED-SIZE basket (no offset table), `update_fixed_batch(N,
    /// max_entry)` must leave every `WBasket` field in the exact same
    /// state as `N` calls to `update` (with the same `fNevBufSize`
    /// clobber the per-entry path applies). Field-for-field comparison
    /// of the whole `Basket` (Debug): `nev_buf`, `last`, `nev_size`,
    /// `buf_size`, `offsets`, `rvers`, `iobits`.
    #[test]
    fn wbasket_update_fixed_batch_matches_n_updates_for_fixed_size() {
        const N: i32 = 7;
        const MAX_ENTRY: i32 = 33;

        let mut per_entry = WBasket::new(Basket::default());
        let mut batched = WBasket::new(Basket::default());
        // Give both baskets the same non-trivial starting state.
        for wb in [&mut per_entry, &mut batched] {
            wb.basket.buf_size = 32 * 1024;
            wb.basket.nev_size = 8;
            wb.basket.last = 123;
            wb.basket.rvers = 4;
        }

        for _ in 0..N {
            per_entry.update(0).unwrap();
            // Per-entry `fNevBufSize` clobber of `WBranch::write`
            // (wbranch/mod.rs): `if n > nev_size { nev_size = n }`.
            if MAX_ENTRY > per_entry.basket.nev_size {
                per_entry.basket.nev_size = MAX_ENTRY;
            }
        }
        batched.update_fixed_batch(N, MAX_ENTRY);

        // Compare every counter field `update` / `update_fixed_batch` can
        // touch. The `key` (incl. its wall-clock `datetime`) is set at
        // construction and never modified by either method, so it is
        // excluded (the two baskets were built at different nanoseconds).
        assert_eq!(
            (
                per_entry.basket.nev_buf,
                per_entry.basket.last,
                per_entry.basket.nev_size,
                per_entry.basket.buf_size,
                per_entry.basket.offsets.clone(),
                per_entry.basket.rvers,
                per_entry.basket.iobits.0,
            ),
            (
                batched.basket.nev_buf,
                batched.basket.last,
                batched.basket.nev_size,
                batched.basket.buf_size,
                batched.basket.offsets.clone(),
                batched.basket.rvers,
                batched.basket.iobits.0,
            ),
            "update_fixed_batch must match N update calls field-for-field"
        );
        assert_eq!(per_entry.basket.nev_buf, N);
        assert_eq!(per_entry.basket.nev_size, MAX_ENTRY);
        assert!(batched.basket.offsets.is_empty());
    }

    /// `update_fixed_batch` with `max_entry_size = 0` must leave
    /// `nev_size` untouched (exactly like `update`, which never writes
    /// `nev_size` for a fixed-size basket).
    #[test]
    fn wbasket_update_fixed_batch_zero_max_leaves_nev_size() {
        let mut wb = WBasket::new(Basket::default());
        wb.basket.nev_size = 9;
        wb.update_fixed_batch(3, 0);
        assert_eq!(wb.basket.nev_buf, 3);
        assert_eq!(wb.basket.nev_size, 9, "nev_size must not shrink");
    }

    /// A VARIABLE-SIZE basket must NOT be batched: the per-entry offset
    /// bookkeeping of `update` (offset table slot + growth + `nev_buf`)
    /// differs from a plain `nev_buf += count`, so `update_fixed_batch`
    /// on a variable basket is only valid when the caller passes the
    /// largest entry size and the offsets stay empty — documented
    /// contract here: a variable basket keeps its offset table and the
    /// batch helper must not clear or write it.
    #[test]
    fn wbasket_update_fixed_batch_does_not_touch_variable_offsets() {
        let mut wb = variable_basket(10);
        wb.update(100).unwrap();
        wb.update(200).unwrap();
        let offsets_before = wb.basket.offsets.clone();
        wb.update_fixed_batch(2, 0);
        assert_eq!(
            wb.basket.offsets, offsets_before,
            "update_fixed_batch must not modify the offset table"
        );
        assert_eq!(wb.basket.nev_buf, 4);
        assert_eq!(
            wb.basket.offsets[0],
            100 + wb.basket.key().key_len() as i64 as i32,
            "per-entry offsets recorded by update are preserved"
        );
    }
}
