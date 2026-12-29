use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::{Error, Unmarshaler, ensure_maximum_supported_version};
#[cfg(test)]
use crate::riofs::file::RootFileReader;
use crate::root::traits::Named;
use crate::rtree::tree::tio_features::TioFeatures;
use crate::rtypes::FactoryItemRead;
use crate::{Branch, Object, RootFile, factory_fn_register_impl, rvers};
use log::trace;

#[derive(Debug)]
pub(crate) struct Basket {
    key: crate::riofs::Key,
    pub(crate) nev_buf: i32,
    pub(crate) last: i32,
    pub(crate) nev_size: i32,
    pub(crate) buf_size: i32,
    pub(crate) offsets: Vec<i32>,
    pub(crate) rvers: i16,
    pub(crate) iobits: TioFeatures,
}

impl Default for Basket {
    fn default() -> Self {
        Basket {
            key: crate::riofs::Key::default(),
            nev_buf: 0,
            last: 0,
            nev_size: 0,
            buf_size: 0,
            offsets: Vec::new(),
            rvers: rvers::BASKET,
            iobits: TioFeatures::default(),
        }
    }
}

impl Named for Basket {
    fn name(&self) -> &'_ str {
        self.key.name()
    }
}

impl TryFrom<Box<dyn FactoryItemRead>> for Basket {
    type Error = crate::rbytes::Error;

    fn try_from(obj: Box<dyn FactoryItemRead>) -> crate::rbytes::Result<Self> {
        let cls = obj.class().to_string();
        obj.downcast::<Basket>()
            .map(|b| *b)
            .map_err(|_| crate::rbytes::Error::Format(format!("expected TBasket, got `{cls}`")))
    }
}

/// Sometimes n_entry_buf in basket does not correspond to number of entries in Basket
/// The idea is to divide len of vec by the size chunck_size (in Tbranch)
#[derive(Debug)]
pub(crate) enum BasketData {
    TrustNEntries((i32, Vec<u8>)),
    UnTrustNEntries((i32, Vec<u8>, Vec<i32>)),
}

impl Basket {
    pub(crate) fn new_from_branch_name(
        b: &Branch,
        cycle: i16,
        buf_size: i32,
        offset_len: i32,
        tree_name: &str,
        f: &RootFile,
        seek_pdir: i64,
    ) -> Self {
        let mut basket = Basket {
            key: crate::riofs::Key::new_key_for_basket_internal(
                b.name().to_string(),
                tree_name.to_string(),
                "TBasket".to_string(),
                cycle,
                f,
                seek_pdir,
            ),
            nev_buf: 0,
            last: 0,
            nev_size: offset_len,
            buf_size,
            offsets: Vec::with_capacity(1000),
            ..Default::default()
        };
        // trace!(";Basket.new_from_branch.basket.value:{:?}", &basket);
        trace!(
            ";Basket.new_from_branch.basket.nev_size:{:?}",
            basket.nev_size
        );
        trace!(
            ";Basket.new_from_branch.basket.offsets:{:?}",
            basket.offsets
        );
        basket.offsets.resize(basket.nev_size as usize, 0);
        trace!(
            ";Basket.new_from_branch.basket.offsets:{:?}",
            basket.offsets
        );
        basket
    }

    /// Build a basket for a branch with a prebuilt basket key (Lot 7a split
    /// writing): the split child branches share the tree's `seek_pdir`
    /// context, and their basket keys are built by the split writer
    /// ([`WSplitBranch`](crate::rtree::branch::wbranch::WSplitBranch)) with
    /// the child branch name, the tree name and the cycle.
    pub(crate) fn new_from_key(
        b: &Branch,
        key: crate::riofs::Key,
        buf_size: i32,
        offset_len: i32,
    ) -> Self {
        let mut basket = Basket {
            key,
            nev_buf: 0,
            last: 0,
            nev_size: offset_len,
            buf_size,
            offsets: Vec::with_capacity(1000),
            ..Default::default()
        };
        basket.offsets.resize(basket.nev_size as usize, 0);
        trace!(";Basket.new_from_key.basket:{:?}", basket);
        let _ = b;
        basket
    }

    /// Decode the basket payload from an already-read full basket buffer
    /// (`[header][payload]`), avoiding a second `read_at` call and reusing
    /// `raw_buf` as scratch storage for compressed baskets.
    pub(crate) fn raw_data_from_raw_buf(
        &self,
        raw_buf: &mut Vec<u8>,
    ) -> crate::riofs::Result<BasketData> {
        let ret = self.key.payload_from_raw_basket(raw_buf)?;
        self.split_basket_payload(ret)
    }

    #[cfg(test)]
    pub(crate) fn raw_data(&self, file: &mut RootFileReader) -> crate::riofs::Result<BasketData> {
        // Lot H5: I/O failures propagate instead of `.unwrap()`.
        let ret = self.key.bytes(file, None)?;
        self.split_basket_payload(ret)
    }

    fn split_basket_payload(&self, mut ret: Vec<u8>) -> crate::riofs::Result<BasketData> {
        if self.border() != self.uncompressed_bytes() {
            // The compressed payload is `[data (border bytes)] [offset table]`
            // where each entry offset is a big-endian i32 relative to the key.
            // Validate `border` before splitting: a negative or out-of-range
            // value used to panic in `split_at` / `as usize`.
            let border = usize::try_from(self.border()).map_err(|_| {
                crate::riofs::Error::Format(format!("negative basket border {}", self.border()))
            })?;
            if border > ret.len() {
                return Err(crate::riofs::Error::Format(format!(
                    "basket border {border} out of range (payload is {} bytes)",
                    ret.len()
                )));
            }

            let byte_offsets = &ret[border..];
            // The offset table must be a whole number of 4-byte offsets.
            let (chunks, remainder) = byte_offsets.as_chunks::<4>();
            if !remainder.is_empty() {
                return Err(crate::riofs::Error::Format(format!(
                    "basket offset table is not 4-byte aligned ({} trailing bytes)",
                    remainder.len()
                )));
            }

            let mut bb: Vec<i32> = Vec::with_capacity(chunks.len());
            for c in chunks {
                bb.push(i32::from_be_bytes([c[0], c[1], c[2], c[3]]) - self.key.key_len());
            }
            // Drop the first offset (the data start), then overwrite the last
            // entry with `border` (the end of the entry data).
            bb.drain(..1);
            let Some(last) = bb.last_mut() else {
                return Err(crate::riofs::Error::Format(
                    "basket offset table is empty".to_string(),
                ));
            };
            *last = self.border();
            // Zero-copy: truncate `ret` in place instead of cloning `data.to_vec()`.
            ret.truncate(border);
            return Ok(BasketData::UnTrustNEntries((self.nev_buf, ret, bb)));
        }

        Ok(BasketData::TrustNEntries((self.nev_buf, ret)))
    }

    ///         If this ``TBasket`` is embedded within its ``TBranch`` (i.e. must be
    //         deserialized as part of the ``TBranch``), then ``is_embedded`` is True.
    //
    //         If this ``TBasket`` is a free-standing object, then ``is_embedded`` is
    //         False.
    pub fn is_embedded(&self) -> bool {
        self.key.n_bytes() <= self.key.key_len()
    }

    pub fn uncompressed_bytes(&self) -> i32 {
        self.key.obj_len()
    }
    // pub fn compressed_bytes(&self) -> i32 {
    //     self.key.n_bytes() - self.key.key_len()
    // }

    pub fn border(&self) -> i32 {
        self.last - self.key.key_len()
    }
    pub fn entry_size(&self) -> i32 {
        self.nev_size
    }
    pub fn nev_buf(&self) -> i32 {
        self.nev_buf
    }

    pub fn key(&self) -> &crate::riofs::Key {
        &self.key
    }
    pub fn offsets(&self) -> &Vec<i32> {
        &self.offsets
    }
    pub fn set_key(&mut self, key: crate::riofs::Key) {
        self.key = key;
    }
}

impl Unmarshaler for Basket {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let _beg = r.pos();
        trace!(";Basket.unmarshal.beg: {}", _beg);
        trace!(";Basket.unmarshal.{}.pos.before.key: {}", _beg, r.pos());
        r.read_object(&mut self.key)?;
        trace!(";Basket.unmarshal.{}.beg.key: {:?}", _beg, self.key);

        if self.class() != "TBasket" {
            return Err(Error::Format(format!(
                "wrong class: expected `TBasket`, found `{}`",
                self.class()
            )));
        }

        trace!(";Basket.unmarshal.{}.pos_after_header: {}", _beg, r.pos());

        let vers = r.read_i16()?;

        ensure_maximum_supported_version(vers, rvers::BASKET, self.class())?;

        self.buf_size = r.read_i32()?;
        self.nev_size = r.read_i32()?;

        if self.nev_size < 0 {
            return Err(Error::Format(format!(
                "not yet implemented: Basket.unmarshal negative nev_size ({})",
                self.nev_size
            )));
        }

        self.nev_buf = r.read_i32()?;
        self.last = r.read_i32()?;

        let flag = r.read_u8()?;

        trace!(";Basket.unmarshal.{}.last: {}", _beg, self.last);
        trace!(";Basket.unmarshal.{}.buf_size: {}", _beg, self.buf_size);
        trace!(";Basket.unmarshal.{}.nev_size: {}", _beg, self.nev_size);
        trace!(";Basket.unmarshal.{}.nev_buf: {}", _beg, self.nev_buf);
        trace!(";Basket.unmarshal.{}.fNbytes: {}", _beg, self.key.n_bytes());
        trace!(";Basket.unmarshal.{}.flag: {}", _beg, flag);
        trace!(
            ";Basket.unmarshal.{}.is_embedded: {}",
            _beg,
            self.is_embedded()
        );

        if self.last > self.buf_size {
            self.buf_size = self.last;
        }

        let mut must_gen_offsets = false;
        let flag = if flag >= 80 {
            must_gen_offsets = true;
            flag - 80
        } else {
            flag
        };

        trace!(";Basket.unmarshal.{}.flag: {}", _beg, flag);
        trace!(
            ";Basket.unmarshal.{}.must_read_offset: {}",
            _beg,
            !must_gen_offsets && flag != 0 && (flag % 10 != 2)
        );

        if !must_gen_offsets && flag != 0 && (flag % 10 != 2) {
            if self.nev_buf > 0 {
                let n = r.read_i32()?;
                self.offsets.reserve(n as usize);
                for _ in 0..n {
                    self.offsets.push(r.read_i32()?);
                }
                if 20 < flag && flag < 40 {
                    return Err(Error::Format(format!(
                        "not yet implemented: Basket.unmarshal flag {} (20 < flag < 40)",
                        flag
                    )));
                }
            }
            if flag > 40 {
                return Err(Error::Format(format!(
                    "not yet implemented: Basket.unmarshal flag {} (> 40 without generated offsets)",
                    flag
                )));
            }
        } else if must_gen_offsets {
            self.offsets.clear();
            if flag <= 40 {
                return Err(Error::Format(format!(
                    ";Basket.unmarshal.{}.flag: {} <= 40",
                    _beg, flag
                )));
            }
        }

        trace!(";Basket.unmarshal.{}.offsets.vec: {:?}", _beg, self.offsets);
        trace!(
            ";Basket.unmarshal.{}.offsets.len: {:?}",
            _beg,
            self.offsets.len()
        );

        if flag == 1 || flag > 10 {
            let mut sz = self.last;
            if vers <= 1 {
                sz = r.read_i32()?;
            }
            let pos = r.pos();
            trace!(";Basket.unmarshal.{}.pos_before_buffer: {}", _beg, pos);
            trace!(";Basket.unmarshal.{}.sz: {}", _beg, sz);

            let buf = r.read_array_u8(sz as usize)?;
            trace!(";Basket.unmarshal.{}.buf.len: {}", _beg, buf.len());

            self.key.set_buffer(buf.to_vec(), true);
            let pos = r.pos();
            trace!(";Basket.unmarshal.{}.pos_after_buffer: {}", _beg, pos);
        }

        trace!(
            ";Basket.unmarshal.{}.key_lenght: {}",
            _beg,
            self.key.key_len()
        );
        trace!(";Basket.unmarshal.{}.border: {}", _beg, self.border());

        trace!(
            ";Basket.unmarshal.{}.key_obj_len: {}",
            _beg,
            self.key.obj_len()
        );

        Ok(())
    }
}

factory_fn_register_impl!(Basket, "TBasket");

#[cfg(test)]
mod tests {
    use super::*;

    /// Marshal a default `Key` into a `WBuffer` and return its bytes.
    fn default_key_bytes() -> Vec<u8> {
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        w.write_object(&crate::riofs::Key::default()).unwrap();
        w.buffer()
    }

    /// Build a TBasket serialization: TKey, vers(i16), buf_size(i32),
    /// nev_size(i32), nev_buf(i32), last(i32), flag(u8), then optional
    /// trailing bytes (e.g. the compressed buffer payload).
    fn basket_bytes(vers: i16, fields: (i32, i32, i32, i32, u8), tail: &[u8]) -> Vec<u8> {
        let mut buf = default_key_bytes();
        buf.extend_from_slice(&vers.to_be_bytes());
        buf.extend_from_slice(&fields.0.to_be_bytes()); // buf_size
        buf.extend_from_slice(&fields.1.to_be_bytes()); // nev_size
        buf.extend_from_slice(&fields.2.to_be_bytes()); // nev_buf
        buf.extend_from_slice(&fields.3.to_be_bytes()); // last
        buf.push(fields.4); // flag
        buf.extend_from_slice(tail);
        buf
    }

    /// Truncated or malformed input must return `Err`, never panic.
    #[test]
    fn basket_unmarshal_truncated_or_malformed_returns_error() {
        // empty buffer: the inner TKey read must fail with Err
        let mut r = RBuffer::new(&[], 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );

        // TKey cut off mid-way (only half of the mandatory fields present)
        let key = default_key_bytes();
        let mut r = RBuffer::new(&key[..key.len() / 2], 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );

        // valid TKey but nothing after it: vers read hits end of buffer
        let mut r = RBuffer::new(&key, 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// Negative `nev_size` used to hit `unimplemented!()`: must now be an Err.
    #[test]
    fn basket_unmarshal_negative_nev_size_returns_error() {
        // (buf_size, nev_size, nev_buf, last, flag)
        let buf = basket_bytes(3, (100, -1, 0, 0, 0), &[]);
        let mut r = RBuffer::new(&buf, 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
        assert!(
            err.to_string().contains("nev_size"),
            "unexpected error message: {err}"
        );
    }

    /// `flag >= 80` (generated offsets) with a resulting flag <= 40 used to
    /// `panic!("...flag: {} <= 40")`: must now be an Err.
    #[test]
    fn basket_unmarshal_generated_offsets_flag_le_40_returns_error() {
        // flag = 90 -> must_gen_offsets = true, flag becomes 10 (<= 40)
        let buf = basket_bytes(3, (100, 10, 2, 50, 90), &[]);
        let mut r = RBuffer::new(&buf, 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
        assert!(err.to_string().contains("flag"), "unexpected error: {err}");
    }

    /// `flag > 40` without generated offsets used to hit `unimplemented!()`.
    #[test]
    fn basket_unmarshal_flag_gt_40_returns_error() {
        // flag = 45: not >= 80, != 0, 45 % 10 = 5 != 2 -> offset-reading path,
        // nev_buf = 0 so no offsets are read, then flag > 40 guard fires.
        let buf = basket_bytes(3, (100, 10, 0, 0, 45), &[]);
        let mut r = RBuffer::new(&buf, 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// `20 < flag < 40` used to hit `unimplemented!()`.
    #[test]
    fn basket_unmarshal_flag_20_to_40_returns_error() {
        // flag = 30, nev_buf = 1 -> one offset is read, then the guard fires.
        let mut tail = Vec::new();
        tail.extend_from_slice(&1i32.to_be_bytes()); // n = 1 offset
        tail.extend_from_slice(&0i32.to_be_bytes()); // the offset itself
        let buf = basket_bytes(3, (100, 10, 1, 0, 30), &tail);
        let mut r = RBuffer::new(&buf, 0);
        let err = Basket::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// Lot H5: `raw_data` used to `.unwrap()` the key payload read and panic
    /// on an out-of-range `border`: it must now return `Err` for out-of-range
    /// (including negative) borders instead of panicking in `split_at`.
    #[test]
    fn raw_data_invalid_border_returns_error() {
        use crate::riofs::file::RootFileReader;
        use std::io::Cursor;

        // Default key: seek_key = 100, key_len = 0, obj_len = 0 -> the
        // payload read returns 0 bytes. `last = 100` makes border = 100,
        // which is out of range of the (empty) payload -> Err(Format), no
        // panic.
        let basket = Basket {
            last: 100, // border = 100, uncompressed_bytes = 0
            ..Default::default()
        };
        let mut reader = RootFileReader::from_reader(Cursor::new(vec![0u8; 200]));
        let err = basket.raw_data(&mut reader).unwrap_err();
        assert!(
            matches!(err, crate::riofs::Error::Format(_)),
            "expected Format error, got {err:?}"
        );

        // Negative border: `last < key_len` -> Err (no `as usize`
        // wraparound panic).
        let basket = Basket {
            last: -5, // border = -5
            ..Default::default()
        };
        let mut reader = RootFileReader::from_reader(Cursor::new(vec![0u8; 200]));
        let err = basket.raw_data(&mut reader).unwrap_err();
        assert!(
            matches!(err, crate::riofs::Error::Format(_)),
            "expected Format error for negative border, got {err:?}"
        );
    }

    #[test]
    fn raw_data_from_raw_buf_rejects_corrupt_key_bounds() {
        use crate::riofs::Key;

        // key_len > raw_buf length
        let basket = Basket {
            key: Key::test_with_lens(120, 120, 0),
            last: 120,
            ..Default::default()
        };
        let mut buf = vec![0u8; 40];
        let err = basket.raw_data_from_raw_buf(&mut buf).unwrap_err();
        assert!(matches!(err, crate::riofs::Error::Format(_)));

        // key_len > n_bytes
        let basket = Basket {
            key: Key::test_with_lens(80, 40, 0),
            last: 80,
            ..Default::default()
        };
        let mut buf = vec![0u8; 100];
        let err = basket.raw_data_from_raw_buf(&mut buf).unwrap_err();
        assert!(matches!(err, crate::riofs::Error::Format(_)));

        // negative obj_len
        let basket = Basket {
            key: Key::test_with_lens(10, 20, -4),
            last: 6,
            ..Default::default()
        };
        let mut buf = vec![0u8; 40];
        let err = basket.raw_data_from_raw_buf(&mut buf).unwrap_err();
        assert!(matches!(err, crate::riofs::Error::Format(_)));
    }

    #[test]
    fn tbranch_reads_each_on_disk_basket_with_exactly_one_read_at() {
        use crate::riofs::file::{ReadAt, RootFileReader};
        use crate::{Compression, RootFile, WriterTree};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingReadAt {
            bytes: Vec<u8>,
            calls: AtomicUsize,
        }

        impl ReadAt for CountingReadAt {
            fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                let start = offset as usize;
                let end = start + buf.len();
                let slice = self.bytes.get(start..end).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "mock read past end")
                })?;
                buf.copy_from_slice(slice);
                Ok(())
            }
        }

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_single_read_at_{}.root",
            std::process::id()
        ));
        {
            let mut file = RootFile::create_with_compression(&path, Compression::None)
                .expect("create fixture");
            let mut tree = WriterTree::new("t").with_basket_size(32 * 1024);
            // 20_000 f64 = 160 KB -> multiple 32 KB baskets on disk.
            tree.new_branch("x", (0..20_000).map(|i| i as f64));
            tree.write(&mut file).expect("write tree");
            file.close().expect("close file");
        }
        let bytes = std::fs::read(&path).expect("read fixture bytes");
        let _ = std::fs::remove_file(&path);

        let counting = Arc::new(CountingReadAt {
            bytes,
            calls: AtomicUsize::new(0),
        });
        let reader = RootFileReader::from_read_at(counting.clone());
        let mut file = RootFile::from_reader(std::io::Cursor::new(counting.bytes.clone()))
            .expect("open from cursor");
        let tree = file.get_tree("t").expect("get tree");
        let branch = tree.branch("x").expect("branch x");
        let crate::Branch::Base(mut tb) = branch.clone() else {
            panic!("expected TBranch");
        };
        let expected_baskets = tb.basket_bytes.iter().filter(|&&len| len > 0).count();
        assert!(expected_baskets >= 2, "fixture must span multiple baskets");

        tb.set_reader(Some(reader));
        counting.calls.store(0, Ordering::Relaxed);
        let chunks: Vec<_> = tb
            .try_get_baskets_buffer()
            .collect::<crate::Result<Vec<_>>>()
            .expect("read all baskets");
        assert_eq!(chunks.len(), expected_baskets);
        assert_eq!(
            counting.calls.load(Ordering::Relaxed),
            expected_baskets,
            "each on-disk basket must perform exactly one read_exact_at call"
        );
    }
}

#[cfg(test)]
mod try_from_tests {
    use super::Basket;
    use crate::rtypes::FactoryItemRead;

    /// A `TNamed` factory object is not a `TBasket`: `Basket::try_from`
    /// must return `Err(Error::Format(_))` mentioning the actual class, never
    /// `panic!("expecting Basket")`.
    #[test]
    fn basket_try_from_wrong_class_returns_error() {
        let obj: Box<dyn FactoryItemRead> = Box::new(crate::rbase::Named::default());
        let err = Basket::try_from(obj).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
        assert!(
            err.to_string().contains("TNamed"),
            "unexpected error message: {err}"
        );
    }
}
