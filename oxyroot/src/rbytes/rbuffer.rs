use crate::rbytes::Error;
use crate::rbytes::Error::Misc;
use crate::rbytes::Result;
use crate::rbytes::consts::{kByteCountMask, kClassMask, kMapOffset, kNewClassTag, kNullTag};
use crate::rbytes::rbuffer::RBufferRefsItem::{Func, SkippedClass};
use crate::rbytes::{Header, StreamerInfoContext, Unmarshaler, UnmarshalerInto};
use crate::rtypes;
use crate::rtypes::FactoryItemRead;
use crate::rtypes::factory::FactoryBuilderValue;
use log::trace;
use std::cmp::min;
use std::collections::HashMap;
use std::io::Read;
use std::mem::size_of;
use std::str::from_utf8;

#[derive(Default, Debug)]
struct Rbuff<'a> {
    p: &'a [u8],
    c: usize,
}

impl<'a> Rbuff<'a> {
    // fn extract_as_array_ref<const N: usize>(&mut self) -> Result<&'_ [u8; N]> {
    //     let buf: &[u8; N] = &self.p[self.c..(self.c + N)].try_into()?;
    //     self.c += N;
    //     Ok(buf)
    // }

    /// Returns an `Err(Error::Misc)` instead of panicking when fewer
    /// than `n` bytes remain in the buffer (truncated/malformed input).
    fn check_extract_n(&self, n: usize) -> Result<()> {
        if self.c.checked_add(n).is_none_or(|end| end > self.p.len()) {
            return Err(Error::Misc(format!(
                "rbuffer: unexpected end of buffer: requested {} bytes at offset {}, only {} available",
                n,
                self.c,
                self.p.len().saturating_sub(self.c)
            )));
        }
        Ok(())
    }

    fn extract_const_n<const N: usize>(&mut self) -> Result<&[u8]> {
        self.check_extract_n(N)?;
        let buf = &self.p[self.c..(self.c + N)];
        self.c += N;
        Ok(buf)
    }

    fn extract_as_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.check_extract_n(N)?;
        let buf: [u8; N] = self.p[self.c..(self.c + N)].as_ref().try_into()?;
        self.c += N;
        Ok(buf)
    }

    fn extract_n(&mut self, n: usize) -> Result<&[u8]> {
        self.check_extract_n(n)?;
        let buf = &self.p[self.c..(self.c + n)];
        self.c += n;
        Ok(buf)
    }

    fn extract_until<F>(&mut self, n: usize, pred: F) -> Result<&'a [u8]>
    where
        F: FnMut(&u8) -> bool,
    {
        let m = min(self.c + n, self.p.len());
        let buf = &self.p[self.c..m];
        let mut iter = buf.split(pred);
        if let Some(buf) = iter.next() {
            self.c += buf.len() + 1;
            return Ok(buf);
        }
        Ok(buf)
    }

    // pub fn visible_buffer(&self) -> &'_ [u8] {
    //     &self.p[self.c..]
    // }
}

impl<'a> Read for Rbuff<'a> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.c >= self.p.len() {
            return Ok(0);
        }

        buf.copy_from_slice(&self.p[self.c..self.c + buf.len()]);
        self.c += buf.len();
        Ok(buf.len())

        // fn copy_slice(dst: &mut [u8], src: &[u8]) -> usize {
        //     let mut c = 0;
        //     for (d, s) in dst.iter_mut().zip(src.iter()) {
        //         *d = *s;
        //         c += 1;
        //     }
        //     c
        // }
        //
        // let n = copy_slice(buf, &self.p[self.c..]);
        // self.c += n;
        // Ok(n)
    }
}

#[derive(Debug)]
pub(crate) enum RBufferRefsItem {
    Func(FactoryBuilderValue),
    SkippedClass(String),
    // Obj(&'a Box<dyn FactoryItem>),
}

/// Helper struct to parse data read in file
///
/// Provided by [crate::Branch::get_basket] as argument in lambda function.
#[derive(Default, Debug)]
pub struct RBuffer<'a> {
    r: Rbuff<'a>,
    offset: u32,
    // sictx: Option<&'a dyn StreamerInfoContext>,
    refs: HashMap<i64, RBufferRefsItem>,
    skip_header: Option<i32>,
}

impl<'a> RBuffer<'a> {
    pub fn new(data: &[u8], offset: u32) -> RBuffer<'_> {
        RBuffer {
            r: Rbuff { p: data, c: 0 },
            offset,

            ..Default::default()
        }
    }

    pub(crate) fn with_info_context(self, _ctx: Option<&'a dyn StreamerInfoContext>) -> Self {
        // self.sictx = ctx;
        self
    }

    pub fn len(&self) -> i64 {
        self.r.p.len() as i64 - self.r.c as i64
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }

    pub fn pos(&self) -> i64 {
        self.r.c as i64 + self.offset as i64
    }

    pub fn set_pos(&mut self, pos: i64) {
        let pos = pos - self.offset as i64;
        assert!(pos >= 0);
        self.r.c = pos as usize;
    }

    pub fn skip(&mut self, s: i64) -> Result<()> {
        self.set_pos(self.pos() + s);
        Ok(())
    }

    pub fn rewind(&mut self, s: i64) -> Result<()> {
        self.set_pos(self.pos() - s);
        Ok(())
    }

    /// read u8 from inner buffer
    pub fn read_u8(&mut self) -> Result<u8> {
        const SIZE: usize = size_of::<u8>();
        // let mut buf = [0_u8; SIZE];
        // self.r.read(&mut buf)?;
        // let buf = self.r.extract_as_array::<SIZE>()?;
        let buf = self.r.extract_const_n::<SIZE>()?;
        Ok(u8::from_be_bytes(buf.try_into()?))
    }

    pub fn read_array_u8_into(&mut self, arr: &mut [u8]) -> Result<()> {
        for item in arr {
            *item = self.read_u8()?;
        }
        Ok(())
    }

    pub fn read_array_u8(&mut self, n: usize) -> Result<&'_ [u8]> {
        self.r.extract_n(n)
    }

    pub fn read_i8(&mut self) -> Result<i8> {
        const SIZE: usize = size_of::<i8>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(i8::from_be_bytes(buf))
    }

    pub fn read_bool(&mut self) -> Result<bool> {
        Ok(self.read_i8()? != 0)
    }

    pub fn read_u16(&mut self) -> Result<u16> {
        const SIZE: usize = size_of::<u16>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(u16::from_be_bytes(buf))
    }

    pub fn read_i16(&mut self) -> Result<i16> {
        const SIZE: usize = size_of::<i16>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(i16::from_be_bytes(buf))
    }

    pub fn read_array_i16_into(&mut self, arr: &mut [i16]) -> Result<()> {
        for item in arr {
            *item = self.read_i16()?;
        }
        Ok(())
    }

    pub fn read_i32(&mut self) -> Result<i32> {
        const SIZE: usize = size_of::<i32>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(i32::from_be_bytes(buf))
    }

    pub fn read_array_i32(&mut self, arr: &mut [i32]) -> Result<()> {
        for item in arr {
            *item = self.read_i32()?;
        }
        Ok(())
    }

    pub fn read_u32(&mut self) -> Result<u32> {
        const SIZE: usize = size_of::<u32>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(u32::from_be_bytes(buf))
    }

    pub fn read_i64(&mut self) -> Result<i64> {
        const SIZE: usize = size_of::<i64>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(i64::from_be_bytes(buf))
    }

    pub fn read_array_i64(&mut self, arr: &mut [i64]) -> Result<()> {
        for item in arr {
            *item = self.read_i64()?;
        }
        Ok(())
    }

    pub fn read_u64(&mut self) -> Result<u64> {
        const SIZE: usize = size_of::<u64>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(u64::from_be_bytes(buf))
    }

    pub fn read_f64(&mut self) -> Result<f64> {
        const SIZE: usize = size_of::<f64>();
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(f64::from_be_bytes(buf))
    }

    pub fn read_f32(&mut self) -> Result<f32> {
        const SIZE: usize = size_of::<f32>();
        // let buf = self.r.extract_as_array::<SIZE>()?;
        // Ok(f32::from_be_bytes(buf))
        let buf = self.r.extract_as_array::<SIZE>()?;
        Ok(f32::from_be_bytes(buf))
    }

    pub fn read_object_into<T: UnmarshalerInto<Item = T>>(&mut self) -> Result<T> {
        // trace!("pos = {} buf = {:?}", self.pos(), self.r.p);
        // trace!("vbuf = {:?}", self.r.visible_buffer());
        T::unmarshal_into(self)
    }

    pub(crate) fn read_object<T: Unmarshaler>(&mut self, obj: &mut T) -> Result<()> {
        obj.unmarshal(self)
    }

    pub(crate) fn read_boxed_object(
        &mut self,
        obj: &mut Box<dyn rtypes::FactoryItemRead>,
    ) -> Result<()> {
        obj.unmarshal(self)
    }

    pub(crate) fn read_object_any_into(&mut self) -> Result<Option<Box<dyn FactoryItemRead>>> {
        self.read_object_any_impl(false)
    }

    pub(crate) fn read_object_any_or_skip(&mut self) -> Result<Option<Box<dyn FactoryItemRead>>> {
        self.read_object_any_impl(true)
    }

    pub(crate) fn skip_object_any(&mut self) -> Result<()> {
        let bcnt = self.read_u32()?;
        let mut vers = 0;
        let tag: u32;
        let mut start = 0;

        if (bcnt as i64) & kByteCountMask == 0 || (bcnt as i64) == kNewClassTag {
            tag = bcnt;
        } else {
            vers = 1;
            start = self.pos();
            tag = self.read_u32()?;
        }

        let tag64 = tag as i64;
        if tag64 & kClassMask == 0 {
            if tag64 == kNullTag {
                return Ok(());
            }
            if tag == 1 {
                return Err(Misc(
                    "rbytes: tag == 1 means 'self'; not implemented yet".to_string(),
                ));
            }
            if vers > 0 {
                let end_pos = start + ((bcnt as i64) & !kByteCountMask);
                self.skip_to_end_pos(end_pos)?;
            }
            return Ok(());
        }

        if tag64 == kNewClassTag {
            let cname = self.read_cstring(80)?;
            if vers > 0 {
                let ref_item = match rtypes::FACTORY.get(cname) {
                    Ok(fct) => Func(*fct),
                    Err(_) => SkippedClass(cname.to_string()),
                };
                self.refs.insert(start + kMapOffset, ref_item);
                let end_pos = start + ((bcnt as i64) & !kByteCountMask);
                return self.skip_to_end_pos(end_pos);
            }
            return Err(Misc(format!(
                "rbytes: cannot skip class '{}' without byte count",
                cname
            )));
        }

        if vers > 0 {
            let end_pos = start + ((bcnt as i64) & !kByteCountMask);
            return self.skip_to_end_pos(end_pos);
        }

        Err(Misc(
            "rbytes: cannot skip object reference without byte count".to_string(),
        ))
    }

    fn skip_to_end_pos(&mut self, end_pos: i64) -> Result<()> {
        let cur = self.pos();
        let max_pos = self.offset as i64 + self.r.p.len() as i64;
        if end_pos < cur || end_pos > max_pos {
            return Err(Misc(format!(
                "rbytes: invalid skip end position {end_pos} (cur={cur}, max={max_pos})"
            )));
        }
        self.set_pos(end_pos);
        Ok(())
    }

    fn read_object_any_impl(
        &mut self,
        skip_unknown: bool,
    ) -> Result<Option<Box<dyn FactoryItemRead>>> {
        let _beg = self.pos();
        // if (_beg == 868) {
        //     panic!(";rbuffer.ReadObjectAny.beg: {}", _beg);
        // }
        trace!(";rbuffer.ReadObjectAny.beg: {}", _beg);
        trace!(";rbuffer.ReadObjectAny.a{}.beg: {}", _beg, _beg);
        let bcnt = self.read_u32()?;
        let mut vers = 0;
        let tag: u32;
        let mut start = 0;

        if (bcnt as i64) & kByteCountMask == 0 || (bcnt as i64) == kNewClassTag {
            tag = bcnt;
            // bcnt = 0;
        } else {
            vers = 1;
            start = self.pos();
            tag = self.read_u32()?;
        }

        let end_pos = if vers > 0 {
            Some(start + ((bcnt as i64) & !kByteCountMask))
        } else {
            None
        };

        trace!(";rbuffer.ReadObjectAny.a{}.tag: {}", _beg, tag);

        // trace!(
        //     "\t\t beg = {} bcnt = {} start = {} tag = {}",
        //     beg,
        //     bcnt,
        //     start,
        //     tag
        // );

        let tag64 = tag as i64;

        // trace!(
        //     "read_object_any_into: before case, pos = {}, tag64 = {tag64}",
        //     self.pos()
        // );

        trace!(
            ";rbuffer.ReadObjectAny.a{}.kClassMask.value: {}",
            _beg,
            tag64 & kClassMask
        );
        trace!(
            ";rbuffer.ReadObjectAny.a{}.kNewClassTag.value: {}",
            _beg,
            tag64 == kNewClassTag
        );

        if tag64 & kClassMask == 0 {
            if tag64 == kNullTag {
                trace!(
                    ";rbuffer.ReadObjectAny.a{}.kClassMask.kNullTag: {}",
                    _beg, true
                );
                return Ok(None);
            }

            if tag == 1 {
                return Err(Misc(
                    "rbytes: tag == 1 means 'self'; not implemented yet".to_string(),
                ));
            }

            // warn!("Sadly return None");

            Ok(None)

            // let o = &self.refs.get(&tag64);
            //
            // trace!("self.refs = {:?}", self.refs);
            // trace!("o = {:?}", o);
        } else if tag64 == kNewClassTag {
            trace!(
                ";rbuffer.ReadObjectAny.a{}.kNewClassTag.pos: {}",
                _beg,
                self.pos()
            );
            let cname = self.read_cstring(80)?;

            trace!(
                ";rbuffer.ReadObjectAny.a{}.kNewClassTag.cname: {}",
                _beg, cname
            );
            trace!(
                ";rbuffer.ReadObjectAny.a{}.kNewClassTag.vers: {}",
                _beg, vers
            );

            // trace!("cname = {}", cname);
            let fct = match rtypes::FACTORY.get(cname) {
                Ok(fct) => fct,
                Err(e) => {
                    if skip_unknown && let Some(end) = end_pos {
                        self.refs
                            .insert(start + kMapOffset, SkippedClass(cname.to_string()));
                        self.skip_to_end_pos(end)?;
                        return Ok(None);
                    }
                    return Err(e.into());
                }
            };

            if vers > 0 {
                trace!(
                    "fct start = {} kMapOffset = {}, start + kMapOffset = {}",
                    start,
                    kMapOffset,
                    start + kMapOffset
                );
                self.refs.insert(start + kMapOffset, Func(*fct));
                // todo!()
            } else {
                return Err(Error::Misc(
                    "RBuffer::read_object_any_into: version 0 object-any tag is not supported"
                        .to_string(),
                ));
            }

            let mut obj: Box<dyn rtypes::FactoryItemRead> = fct();

            let pos = self.pos();
            trace!(
                ";rbuffer.ReadObjectAny.a{}.kNewClassTag.pos_before_object: {}",
                _beg, pos
            );

            // obj.unmarshal(self);
            self.read_boxed_object(&mut obj)?;

            if vers > 0 {

                // self.refs.insert(beg + kMapOffset, Obj(&obj));
                // todo!()
            } else {
                return Err(Misc(
                    "RBuffer::read_object_any_into: version 0 object-any tag is not supported"
                        .to_string(),
                ));
            }

            Ok(Some(obj))
        } else {
            // trace!(";rbuffer.ReadObjectAny.default.{}", tag64);
            // trace!(";rbuffer.ReadObjectAny.default.{}.tag64: {}", tag64, tag64);
            let uref = tag64 & !kClassMask;

            trace!(";rbuffer.ReadObjectAny.a{}.default.uref: {}", _beg, uref);

            trace!("fct tag64 = {} uref = {}", tag64, uref);

            // trace!(";rbuffer.ReadObjectAny.default.{}.uref: {}", tag64, uref);

            let fct = match self.refs.get(&uref) {
                Some(Func(fct)) => fct,
                Some(SkippedClass(cname)) => {
                    if skip_unknown && let Some(end) = end_pos {
                        self.skip_to_end_pos(end)?;
                        return Ok(None);
                    }
                    return Err(Misc(format!(
                        "rbytes: class '{}' is not registered in factory",
                        cname
                    )));
                }
                None => {
                    return Err(Misc(format!(
                        "rbytes: unknown factory reference tag {}",
                        uref
                    )));
                }
            };

            let mut obj: Box<dyn rtypes::FactoryItemRead> = fct();
            self.read_boxed_object(&mut obj)?;
            Ok(Some(obj))
        }
    }

    pub fn read_string(&mut self) -> Result<&str> {
        let u8 = self.read_u8()?;
        let n = if u8 == 255 {
            // large string
            self.read_u32()?
        } else {
            u8 as u32
        };

        if n == 0 {
            return Ok("");
        }

        // trace!("read_string, n = {}", n);

        let buf = self.r.extract_n(n as usize)?;

        // trace!("read_string: buf = {:?}", buf);

        let s = from_utf8(buf)?;
        // trace!("read_string = {}", s);
        Ok(s)
    }

    /// Read one `std::string` data member of a flat custom struct, the mirror
    /// of [`WBuffer::write_stl_string_member`](crate::rbytes::wbuffer::WBuffer::write_stl_string_member):
    ///
    /// ```text
    /// [masked u32 byte count][00][0A][length][raw UTF-8 bytes]
    /// ```
    ///
    /// The masked u32 count is verified against the bytes consumed by the
    /// string block (`00 0A` + length prefix + raw bytes) and the `00 0A`
    /// marker is checked, so a corrupt stream fails loudly instead of
    /// silently misframing the following members.
    ///
    /// `pub` so the test-suite closures (which decode raw struct entries
    /// member by member) can call it.
    pub fn read_stl_string_member(&mut self) -> Result<String> {
        let count = self.read_u32()?;
        let cnt = (count & !(kByteCountMask as u32)) as usize;

        let beg = self.r.c;

        // Two-byte streamer marker prefix of every STL-string member.
        let m0 = self.read_u8()?;
        let m1 = self.read_u8()?;
        if m0 != 0 || m1 != 0x0A {
            return Err(Error::Misc(format!(
                "rbytes: read_stl_string_member: expected 00 0A marker, got {m0:02x} {m1:02x}"
            )));
        }

        // Length encoding: one byte for len < 255, or 0xFF + 4-byte BE count.
        let len = match self.read_u8()? {
            255 => self.read_u32()? as usize,
            n => n as usize,
        };

        let bytes = self.r.extract_n(len)?;
        let s = from_utf8(bytes)?.to_string();

        // The masked count must cover exactly the string block consumed.
        let consumed = self.r.c - beg;
        if consumed != cnt {
            return Err(Error::Misc(format!(
                "rbytes: read_stl_string_member: byte count {cnt} != consumed {consumed}"
            )));
        }

        Ok(s)
    }

    /// Read one nested custom struct data member (Lot 6a), the mirror of
    /// [`WBuffer::write_struct_nested_member`](crate::rbytes::wbuffer::WBuffer::write_struct_nested_member):
    ///
    /// ```text
    /// [masked u32 byte count][i16 class version][nested member sequence]
    /// ```
    ///
    /// The masked u32 count is verified against the bytes consumed by the
    /// whole nested block (`version (2) + the nested member sequence`) and
    /// the `i16` class version is checked to be `1` (the class version of a
    /// foreign struct with an on-file streamer info, ROOT `WriteVersion`),
    /// so a corrupt stream fails loudly instead of silently misframing the
    /// following members.
    ///
    /// The nested member sequence is decoded by `decode` — the mirror of the
    /// nested struct's `marshal` (the same bare raw-member encoding as a
    /// top-level struct entry) — so the helper is uniformly recursive.
    ///
    /// `pub` so the test-suite closures (which decode raw struct entries
    /// member by member) can call it.
    pub fn read_struct_nested_member<T>(
        &mut self,
        decode: impl FnOnce(&mut RBuffer<'a>) -> Result<T>,
    ) -> Result<T> {
        let count = self.read_u32()?;
        let cnt = (count & !(kByteCountMask as u32)) as usize;
        let beg = self.r.c;

        // Class version of the nested struct (ROOT WriteVersion: plain i16).
        let version = self.read_i16()?;
        if version != 1 {
            return Err(Error::Misc(format!(
                "rbytes: read_struct_nested_member: expected class version 1, got {version}"
            )));
        }

        let value = decode(self)?;

        // The masked count must cover exactly the nested block consumed
        // (version field + the nested member sequence).
        let consumed = self.r.c - beg;
        if consumed != cnt {
            return Err(Error::Misc(format!(
                "rbytes: read_struct_nested_member: byte count {cnt} != consumed {consumed}"
            )));
        }

        Ok(value)
    }

    /// Read one `[Inner; N]` fixed-size array of custom struct data member
    /// (Lot 6b), the mirror of
    /// [`WBuffer::write_struct_nested_array_member`](crate::rbytes::wbuffer::WBuffer::write_struct_nested_array_member):
    /// `n` CONSECUTIVE per-element `[masked u32 count][i16 class version][member
    /// sequence]` frames, with NO outer array frame and no extra wrapper
    /// (verified empirically against the ROOT-written probe file).
    ///
    /// Each element is decoded by `decode` — the mirror of the nested
    /// struct's `marshal` — so the helper is uniformly recursive.
    pub fn read_struct_nested_array_member<T>(
        &mut self,
        n: usize,
        decode: impl Fn(&mut RBuffer<'a>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.read_struct_nested_member(&decode)?);
        }
        Ok(v)
    }

    /// Read one `std::vector<Inner>` data member of custom struct elements
    /// (Lot 6b), the mirror of
    /// [`WBuffer::write_struct_vec_nested_member`](crate::rbytes::wbuffer::WBuffer::write_struct_vec_nested_member):
    ///
    /// ```text
    /// [masked u32 byte count][u16 version = 0x000A][i32 n_elems][per-element frames]
    /// ```
    ///
    /// where each element frame is the object-wise `[masked u32 count][i16
    /// class version][member sequence]` frame read by
    /// [`RBuffer::read_struct_nested_member`]. The masked u32 count is
    /// verified against the whole block consumed after the count field
    /// (`version (2) + n (4) + all element frames`).
    pub fn read_struct_vec_nested_member<T>(
        &mut self,
        decode: impl Fn(&mut RBuffer<'a>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let (count_raw, n) = self.read_stl_vec_header()?;
        let body_beg = self.r.c;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.read_struct_nested_member(&decode)?);
        }
        // The element frames have a variable width: the masked count covers
        // version (2) + n (4) + all element frames, so the body length is the
        // bytes consumed by the element reads.
        let body = self.r.c - body_beg;
        Self::check_stl_vec_count(count_raw, body)?;
        Ok(v)
    }

    /// Read the `[masked u32 count][u16 version][i32 n]` header of an
    /// in-struct `std::vector<T>` member.
    ///
    /// Returns `(count_raw, n)` where `count_raw` is the raw masked u32 byte
    /// count (handed to [`RBuffer::check_stl_vec_count`] once the element
    /// body has been read) and `n` the element count. The version field must
    /// be `0x000A` (the `TStreamerSTL` write version, verified against the
    /// ROOT 6.40.06 `ProbeAll` probe file).
    fn read_stl_vec_header(&mut self) -> Result<(u32, usize)> {
        let count_raw = self.read_u32()?;

        let version = self.read_u16()?;
        if version != 0x000A {
            return Err(Error::Misc(format!(
                "rbytes: read_stl_vec_header: expected version 0x000A, got {version:04x}"
            )));
        }

        let n = self.read_i32()?;
        if n < 0 {
            return Err(Error::Misc(format!(
                "rbytes: read_stl_vec_header: negative element count {n}"
            )));
        }

        Ok((count_raw, n as usize))
    }

    /// Verify that the masked u32 byte count of the in-struct `std::vector`
    /// header read by [`RBuffer::read_stl_vec_header`] covered exactly the
    /// bytes consumed by the whole block that follows the count field
    /// (`version (2) + n (4) + body`), where `body` is `n * width` bytes for
    /// fixed-width elements or the total string-block length for
    /// `vector<string>` (pass `body` accordingly).
    fn check_stl_vec_count(count_raw: u32, body: usize) -> Result<()> {
        let cnt = (count_raw & !(kByteCountMask as u32)) as usize;
        let expected = 2 + 4 + body;
        if cnt != expected {
            return Err(Error::Misc(format!(
                "rbytes: read_stl_vec: byte count {cnt} != expected {expected}"
            )));
        }
        Ok(())
    }

    /// Read one `std::vector<i8>` data member of a flat custom struct, the
    /// mirror of
    /// [`WBuffer::write_stl_vec_i8`](crate::rbytes::wbuffer::WBuffer::write_stl_vec_i8).
    pub fn read_stl_vec_i8(&mut self) -> Result<Vec<i8>> {
        self.read_stl_vec_fixed(1, |r| r.read_i8())
    }

    /// Unsigned twin of [`RBuffer::read_stl_vec_i8`].
    pub fn read_stl_vec_u8(&mut self) -> Result<Vec<u8>> {
        self.read_stl_vec_fixed(1, |r| r.read_u8())
    }

    /// See [`RBuffer::read_stl_vec_i8`]; `width` = 2.
    pub fn read_stl_vec_i16(&mut self) -> Result<Vec<i16>> {
        self.read_stl_vec_fixed(2, |r| r.read_i16())
    }

    /// Unsigned twin of [`RBuffer::read_stl_vec_i16`].
    pub fn read_stl_vec_u16(&mut self) -> Result<Vec<u16>> {
        self.read_stl_vec_fixed(2, |r| r.read_u16())
    }

    /// See [`RBuffer::read_stl_vec_i8`]; `width` = 4.
    pub fn read_stl_vec_i32(&mut self) -> Result<Vec<i32>> {
        self.read_stl_vec_fixed(4, |r| r.read_i32())
    }

    /// Unsigned twin of [`RBuffer::read_stl_vec_i32`].
    pub fn read_stl_vec_u32(&mut self) -> Result<Vec<u32>> {
        self.read_stl_vec_fixed(4, |r| r.read_u32())
    }

    /// See [`RBuffer::read_stl_vec_i8`]; `width` = 8.
    pub fn read_stl_vec_i64(&mut self) -> Result<Vec<i64>> {
        self.read_stl_vec_fixed(8, |r| r.read_i64())
    }

    /// Unsigned twin of [`RBuffer::read_stl_vec_i64`].
    pub fn read_stl_vec_u64(&mut self) -> Result<Vec<u64>> {
        self.read_stl_vec_fixed(8, |r| r.read_u64())
    }

    /// See [`RBuffer::read_stl_vec_i8`]; `width` = 4 (float).
    pub fn read_stl_vec_f32(&mut self) -> Result<Vec<f32>> {
        self.read_stl_vec_fixed(4, |r| r.read_f32())
    }

    /// See [`RBuffer::read_stl_vec_i8`]; `width` = 8 (double).
    pub fn read_stl_vec_f64(&mut self) -> Result<Vec<f64>> {
        self.read_stl_vec_fixed(8, |r| r.read_f64())
    }

    /// See [`RBuffer::read_stl_vec_i8`]: `bool` elements are ONE byte each
    /// (`00`/`01`), NOT bit-packed (ROOT 6.40.06 `vector<bool>` framing).
    pub fn read_stl_vec_bool(&mut self) -> Result<Vec<bool>> {
        self.read_stl_vec_fixed(1, |r| r.read_bool())
    }

    /// Read a fixed-width `std::vector<T>` member: header + `n` elements of
    /// `width` bytes each, verifying the masked byte count against the whole
    /// consumed block (`version (2) + n (4) + n * width`).
    fn read_stl_vec_fixed<T>(
        &mut self,
        width: usize,
        read_elem: impl Fn(&mut RBuffer<'a>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let (count_raw, n) = self.read_stl_vec_header()?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(read_elem(self)?);
        }
        Self::check_stl_vec_count(count_raw, n * width)?;
        Ok(v)
    }

    /// Read one `std::vector<std::string>` data member of a flat custom
    /// struct, the mirror of
    /// [`WBuffer::write_stl_vec_string`](crate::rbytes::wbuffer::WBuffer::write_stl_vec_string):
    /// each element is the bare `TBufferFile::WriteStdString` framing
    /// (`[u8 length]` or `[0xFF][i32 BE length]`, then the raw UTF-8 bytes)
    /// with NO per-element `00 0A` header.
    pub fn read_stl_vec_string(&mut self) -> Result<Vec<String>> {
        let (count_raw, n) = self.read_stl_vec_header()?;
        let body_beg = self.r.c;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.read_stl_string_element()?);
        }
        // The string element width is variable: the masked count covers
        // version (2) + n (4) + all the string blocks, so the body length is
        // the bytes consumed by the element reads.
        let body = self.r.c - body_beg;
        Self::check_stl_vec_count(count_raw, body)?;
        Ok(v)
    }

    /// Read one bare `TBufferFile::WriteStdString` element (the framing used
    /// INSIDE a `vector<string>` member: no `00 0A` header), the mirror of
    /// the per-element encoding of
    /// [`WBuffer::write_stl_vec_string`](crate::rbytes::wbuffer::WBuffer::write_stl_vec_string).
    fn read_stl_string_element(&mut self) -> Result<String> {
        let len = match self.read_u8()? {
            255 => self.read_u32()? as usize,
            n => n as usize,
        };
        let bytes = self.r.extract_n(len)?;
        Ok(from_utf8(bytes)?.to_string())
    }

    pub fn read_cstring(&mut self, n: usize) -> Result<&'a str> {
        let buf = self.r.extract_until(n, |a| *a == 0)?;
        Ok(from_utf8(buf)?)
    }

    pub(crate) fn read_header(&mut self, class: &str) -> crate::rbytes::Result<Header> {
        let mut hdr = Header {
            _name: String::from(class),
            pos: self.pos(),
            ..Default::default()
        };

        // trace!(">>read_header, pos = {}", self.pos());

        let bcnt = self.read_u32()? as i64;

        if bcnt & kByteCountMask != 0 {
            hdr.len = (bcnt & !kByteCountMask) as u32;
            hdr.vers = self.read_u16()? as i16;
        } else {
            self.set_pos(hdr.pos);
            hdr.vers = self.read_u16()? as i16;
        }

        Ok(hdr)
    }

    /// Verify that the object's serialization consumed exactly the number of
    /// bytes declared in its header byte count.
    ///
    /// Mirrors ROOT's `TBufferFile::CheckByteCount` (io/io/src/TBufferFile.cxx):
    /// when no byte count was written (`hdr.len == 0`), nothing is checked;
    /// otherwise the current position must equal `hdr.pos + 4 + hdr.len`
    /// (the 4 bytes of the byte-count field itself included).
    pub(crate) fn check_header(&self, hdr: &Header) -> Result<()> {
        if hdr.len == 0 {
            return Ok(());
        }

        let expected_end = hdr.pos + 4 + hdr.len as i64;

        if self.pos() != expected_end {
            return Err(Misc(format!(
                "header byte count mismatch for {}: expected pos {}, got {}",
                hdr._name,
                expected_end,
                self.pos()
            )));
        }

        Ok(())
    }

    pub(crate) fn skip_version(&mut self, class: &str) -> Result<()> {
        let version = self.read_i16()?;

        if ((version as i64) & kByteCountMask) != 0 {
            self.read_u16()?;
            self.read_u16()?;
        }

        // ensure!(class.is_empty() || version > 1, "not implemented");

        if version > 1 || class.is_empty() {
            return Ok(());
        }

        Err(Misc(format!(
            "RBuffer::skip_version: unsupported version {version} for class `{class}`"
        )))
    }
    pub fn set_skip_header(&mut self, skip_header: Option<i32>) {
        self.skip_header = skip_header;
    }
    pub fn skip_header(&self) -> Option<i32> {
        self.skip_header
    }

    pub fn do_skip_header(&mut self) -> Result<()> {
        if let Some(s) = self.skip_header() {
            if self.len() < s as i64 {
                return Ok(());
            }

            if self.len() > 1 && s > 1 {
                let mut hdr = [0; 1];
                self.read_array_u8_into(&mut hdr)?;
                self.rewind(1)?;

                if hdr != [64] {
                    return Ok(());
                }
            }

            // let _hdr = self.r.extract_n(s as usize)?;
            //
            self.skip(s.into())?;
        }
        Ok(())
    }
}

// impl<'a> Read for RBuffer<'a> {
//     fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
//         self.r.read(buf)
//     }
// }

#[cfg(test)]
mod tests {
    use crate::rbytes::rbuffer::RBuffer;
    use crate::rbytes::{Error, Header};
    use anyhow::Result;

    #[test]
    fn check_header_ok() -> Result<()> {
        // 4 bytes byte-count + 4 bytes version + 4 bytes payload, pos = 12
        let buf = [0_u8; 12];
        let mut r = RBuffer::new(&buf, 0);
        let hdr = Header {
            _name: String::from("TTest"),
            vers: 1,
            pos: 0,
            len: 8,
        };
        // consume the 12 declared bytes (4-byte count field + 8 bytes payload)
        r.skip(12)?;
        r.check_header(&hdr)?;
        assert_eq!(r.pos(), 12);
        Ok(())
    }

    #[test]
    fn check_header_mismatch() -> Result<()> {
        // only 10 bytes read while the header declares 8 bytes of payload
        let buf = [0_u8; 10];
        let mut r = RBuffer::new(&buf, 0);
        let hdr = Header {
            _name: String::from("TTest"),
            vers: 1,
            pos: 0,
            len: 8,
        };
        r.skip(10)?;
        let err = r.check_header(&hdr).unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn check_header_no_byte_count() -> Result<()> {
        // hdr.len == 0 means no byte count was present: nothing is checked
        let buf = [0_u8; 3];
        let mut r = RBuffer::new(&buf, 0);
        let hdr = Header {
            _name: String::from("TTest"),
            vers: 1,
            pos: 0,
            len: 0,
        };
        r.skip(3)?;
        r.check_header(&hdr)?;
        assert_eq!(r.pos(), 3);
        Ok(())
    }

    #[test]
    fn rbuffer_i32() -> Result<()> {
        let refs: Vec<i32> = vec![0, 32];

        for r in refs.into_iter() {
            let a = r.to_be_bytes();
            let buf = a.as_slice();
            let i = RBuffer::new(buf, 0).read_i32()?;
            assert_eq!(i, r);
        }

        Ok(())
    }

    #[test]
    fn rbuffer_i64() -> Result<()> {
        let refs: Vec<i64> = vec![0, 32, 2i64.pow(31), -5, 2i64.pow(54)];

        for r in refs.into_iter() {
            let a = r.to_be_bytes();
            let buf = a.as_slice();
            let i = RBuffer::new(buf, 0).read_i64()?;
            assert_eq!(i, r);
        }

        Ok(())
    }

    #[test]
    fn rbuffer_i32_seq() -> Result<()> {
        let refs: Vec<i32> = vec![0, 32, -5, 2i32.pow(30)];
        let mut refs_u8 = Vec::new();
        for r in refs.iter() {
            let bytes = r.to_be_bytes();
            for u in bytes.into_iter() {
                refs_u8.push(u)
            }
        }

        let mut buffer = RBuffer::new(refs_u8.as_slice(), 0);

        for r in refs.into_iter() {
            let i = buffer.read_i32()?;
            assert_eq!(i, r);
        }

        Ok(())
    }

    #[test]
    fn read_string_utf8() -> Result<()> {
        // valid empty string (length byte 0)
        let mut r = RBuffer::new(&[0x00], 0);
        assert_eq!(r.read_string()?, "");

        // valid ASCII
        let mut r = RBuffer::new(&[5, b'h', b'e', b'l', b'l', b'o'], 0);
        assert_eq!(r.read_string()?, "hello");

        // valid multi-byte UTF-8: "é" is 0xc3 0xa9, "€" is 0xe2 0x82 0xac
        let mut r = RBuffer::new(&[5, 0xc3, 0xa9, 0xe2, 0x82, 0xac], 0);
        assert_eq!(r.read_string()?, "é€");

        // large string path (length byte 255 followed by a u32 length)
        let mut r = RBuffer::new(&[255, 0, 0, 0, 2, b'h', b'i'], 0);
        assert_eq!(r.read_string()?, "hi");

        // invalid UTF-8 returns Err instead of silently returning ""
        let mut r = RBuffer::new(&[2, 0xff, 0xfe], 0);
        let err = r.read_string().unwrap_err();
        assert!(
            matches!(err, Error::Utf8(_)),
            "expected Error::Utf8, got {err:?}"
        );

        // invalid UTF-8 on the large-string path too
        let mut r = RBuffer::new(&[255, 0, 0, 0, 1, 0xff], 0);
        let err = r.read_string().unwrap_err();
        assert!(
            matches!(err, Error::Utf8(_)),
            "expected Error::Utf8, got {err:?}"
        );

        Ok(())
    }

    #[test]
    fn read_cstring_utf8() -> Result<()> {
        // valid empty string (immediate NUL)
        let mut r = RBuffer::new(&[0x00], 0);
        assert_eq!(r.read_cstring(80)?, "");

        // valid ASCII terminated by NUL within the limit
        let mut r = RBuffer::new(&[b'h', b'i', 0x00, 0xff], 0);
        assert_eq!(r.read_cstring(80)?, "hi");

        // valid multi-byte UTF-8
        let mut r = RBuffer::new(&[0xc3, 0xa9, 0x00], 0);
        assert_eq!(r.read_cstring(80)?, "é");

        // invalid UTF-8 returns Err instead of silently returning ""
        let mut r = RBuffer::new(&[0xff, 0xfe, 0x00], 0);
        let err = r.read_cstring(80).unwrap_err();
        assert!(
            matches!(err, Error::Utf8(_)),
            "expected Error::Utf8, got {err:?}"
        );

        Ok(())
    }

    #[test]
    fn read_array_u8_into() -> Result<()> {
        let refs: Vec<u8> = vec![0, 32, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let mut buffer = RBuffer::new(&refs, 0);
        let mut arr = [0; 13];

        buffer.read_array_u8_into(&mut arr)?;

        assert_eq!(refs.as_slice(), arr);

        Ok(())
    }

    #[test]
    fn read_array_u8() -> Result<()> {
        let refs: Vec<u8> = vec![0, 32, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let mut buffer = RBuffer::new(&refs, 0);

        let arr = buffer.read_array_u8(refs.len())?;

        assert_eq!(refs.as_slice(), arr);

        Ok(())
    }

    #[test]
    fn read_array_i16() -> Result<()> {
        let refs: Vec<i16> = vec![0, 32, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let u8_refs: Vec<u8> = refs.iter().flat_map(|i| i.to_be_bytes().to_vec()).collect();
        let mut buffer = RBuffer::new(&u8_refs, 0);
        let mut arr = [0; 13];
        buffer.read_array_i16_into(&mut arr)?;

        assert_eq!(refs.as_slice(), arr.as_slice());

        Ok(())
    }

    /// Reading fixed-width types from a truncated buffer must return `Err`,
    /// not panic on out-of-range slice indexing.
    #[test]
    fn rbuffer_truncated_input_returns_error() {
        let buf = [0_u8; 3];

        // read_i32 needs 4 bytes but only 3 are available.
        let mut r = RBuffer::new(&buf, 0);
        let err = r.read_i32().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // read_array_u8 for more bytes than available.
        let mut r = RBuffer::new(&buf, 0);
        let err = r.read_array_u8(10).unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // read_string with a length byte declaring more bytes than available.
        let mut r = RBuffer::new(&[200, b'h', b'i'], 0);
        let err = r.read_string().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // Exactly-at-boundary reads still succeed.
        let mut r = RBuffer::new(&buf, 0);
        assert_eq!(r.read_u8().unwrap(), 0);
    }

    /// `read_stl_string_member` is the exact mirror of
    /// `WBuffer::write_stl_string_member`: it must decode every length class
    /// (empty, ASCII, long >254 bytes, multi-byte UTF-8) written by the
    /// writer, and reject a stream whose masked count does not cover the
    /// consumed block.
    #[test]
    fn read_stl_string_member_roundtrips_every_length_class() -> Result<()> {
        let cases: [String; 5] = [
            String::new(),
            "hi".to_string(),
            "x".repeat(300),
            "héllo 🚀".to_string(),
            "y".repeat(255),
        ];

        for s in &cases {
            // write with the writer helper
            let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
            w.write_stl_string_member(s).unwrap();
            let bytes = w.buffer();

            // read back with the reader helper
            let mut r = RBuffer::new(&bytes, 0);
            let got = r.read_stl_string_member().unwrap();
            assert_eq!(&got, s, "round-trip of {:?}", &s[..s.len().min(8)]);
            assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
        }

        Ok(())
    }

    /// `read_stl_string_member` must reject a corrupt stream: a masked count
    /// that does not cover the consumed string block.
    #[test]
    fn read_stl_string_member_rejects_bad_count() {
        // valid block for "hi" with the count field corrupted (0x40000006
        // instead of 0x40000005): the block consumes 5 bytes but the count
        // declares 6.
        let mut bytes = vec![0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x02, b'h', b'i'];
        let mut r = RBuffer::new(&bytes, 0);
        let err = r.read_stl_string_member().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // also reject a missing 00 0A marker
        bytes = vec![0x40, 0x00, 0x00, 0x05, 0x01, 0x0A, 0x02, b'h', b'i'];
        let mut r = RBuffer::new(&bytes, 0);
        let err = r.read_stl_string_member().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// The `read_stl_vec_*` helpers are the exact mirror of the
    /// `write_stl_vec_*` helpers: they must decode every element type and
    /// length class (empty, single, multi, extreme values) written by the
    /// writer, and reject corrupt streams (bad version, bad count, negative
    /// count).
    #[test]
    fn read_stl_vec_roundtrips_every_element_type() {
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        w.write_stl_vec_i8(&[-1, 0, 127]).unwrap();
        w.write_stl_vec_u8(&[0, 255]).unwrap();
        w.write_stl_vec_i16(&[-1, 0, 32767]).unwrap();
        w.write_stl_vec_u16(&[0, 65535]).unwrap();
        w.write_stl_vec_i32(&[i32::MIN, 0, i32::MAX]).unwrap();
        w.write_stl_vec_u32(&[0, u32::MAX]).unwrap();
        w.write_stl_vec_i64(&[i64::MIN, 0, i64::MAX]).unwrap();
        w.write_stl_vec_u64(&[0, u64::MAX]).unwrap();
        w.write_stl_vec_f32(&[-1.5, 0.0, f32::MAX]).unwrap();
        w.write_stl_vec_f64(&[-2.5, 0.0, f64::MAX]).unwrap();
        w.write_stl_vec_bool(&[false, true, true, false]).unwrap();
        w.write_stl_vec_string(&[String::new(), "hi".to_string(), "x".repeat(300)])
            .unwrap();
        let bytes = w.buffer();

        let mut r = RBuffer::new(&bytes, 0);
        assert_eq!(r.read_stl_vec_i8().unwrap(), vec![-1, 0, 127]);
        assert_eq!(r.read_stl_vec_u8().unwrap(), vec![0, 255]);
        assert_eq!(r.read_stl_vec_i16().unwrap(), vec![-1, 0, 32767]);
        assert_eq!(r.read_stl_vec_u16().unwrap(), vec![0, 65535]);
        assert_eq!(r.read_stl_vec_i32().unwrap(), vec![i32::MIN, 0, i32::MAX]);
        assert_eq!(r.read_stl_vec_u32().unwrap(), vec![0, u32::MAX]);
        assert_eq!(r.read_stl_vec_i64().unwrap(), vec![i64::MIN, 0, i64::MAX]);
        assert_eq!(r.read_stl_vec_u64().unwrap(), vec![0, u64::MAX]);
        assert_eq!(r.read_stl_vec_f32().unwrap(), vec![-1.5, 0.0, f32::MAX]);
        assert_eq!(r.read_stl_vec_f64().unwrap(), vec![-2.5, 0.0, f64::MAX]);
        assert_eq!(
            r.read_stl_vec_bool().unwrap(),
            vec![false, true, true, false]
        );
        assert_eq!(
            r.read_stl_vec_string().unwrap(),
            vec![String::new(), "hi".to_string(), "x".repeat(300)]
        );
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
    }

    /// The empty-vector framing (`40 00 00 06 00 0A 00 00 00 00`, 10 bytes)
    /// must decode to an empty vector for every element type (one fresh
    /// buffer per reader, since each read consumes the whole 10-byte block).
    #[test]
    fn read_stl_vec_empty_header_decodes_empty() {
        let bytes = [0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00];

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_i8().unwrap().is_empty());
        assert_eq!(r.pos() as usize, bytes.len());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_u8().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_i16().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_u16().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_i32().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_u32().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_i64().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_u64().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_f32().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_f64().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_bool().unwrap().is_empty());

        let mut r = RBuffer::new(&bytes, 0);
        assert!(r.read_stl_vec_string().unwrap().is_empty());
        assert_eq!(r.pos() as usize, bytes.len());
    }

    /// `read_stl_vec_*` must reject corrupt streams: a version field other
    /// than `00 0A`, a masked byte count that does not cover the whole block,
    /// and a negative element count.
    #[test]
    fn read_stl_vec_rejects_corrupt_streams() {
        // bad version (0x000B instead of 0x000A)
        let mut bytes = vec![0x40, 0x00, 0x00, 0x06, 0x00, 0x0B, 0x00, 0x00, 0x00, 0x00];
        let mut r = RBuffer::new(&bytes, 0);
        let err = r.read_stl_vec_i32().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // bad byte count (declares 7 instead of 6)
        bytes = vec![0x40, 0x00, 0x00, 0x07, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00];
        let mut r = RBuffer::new(&bytes, 0);
        let err = r.read_stl_vec_i32().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // negative element count (-1)
        bytes = vec![0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0xFF, 0xFF, 0xFF, 0xFF];
        let mut r = RBuffer::new(&bytes, 0);
        let err = r.read_stl_vec_i32().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// A two-primitive test struct for the nested framing tests: the bare
    /// member sequence of `marshal` is `code i32` + `pt f32` (8 bytes).
    #[derive(Debug, PartialEq, Clone)]
    struct SimpleNested {
        code: i32,
        pt: f32,
    }

    impl crate::Marshaler for SimpleNested {
        fn marshal(&self, w: &mut crate::rbytes::wbuffer::WBuffer) -> crate::rbytes::Result<i64> {
            let beg = w.pos();
            w.write_i32(self.code)?;
            w.write_f32(self.pt)?;
            Ok(w.pos() - beg)
        }
    }

    /// `read_struct_nested_array_member` must decode the N CONSECUTIVE
    /// per-element `WriteClassBuffer` frames written by
    /// `write_struct_nested_array_member` (no outer array frame), and reject
    /// a corrupt stream (bad per-element count).
    #[test]
    fn read_struct_nested_array_member_roundtrips_and_rejects_corruption() {
        let elems = [
            SimpleNested { code: 7, pt: 1.5 },
            SimpleNested { code: -1, pt: 0.0 },
        ];

        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        w.write_struct_nested_array_member(&elems).unwrap();
        let bytes = w.buffer();

        let mut r = RBuffer::new(&bytes, 0);
        let got = r
            .read_struct_nested_array_member(2, |r| {
                Ok(SimpleNested {
                    code: r.read_i32()?,
                    pt: r.read_f32()?,
                })
            })
            .unwrap();
        assert_eq!(got, elems.to_vec());
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");

        // corrupt the first element frame's count: the read must fail.
        let mut bad = bytes.clone();
        bad[2] ^= 0x01;
        let mut r = RBuffer::new(&bad, 0);
        let err = r
            .read_struct_nested_array_member(2, |r| {
                Ok(SimpleNested {
                    code: r.read_i32()?,
                    pt: r.read_f32()?,
                })
            })
            .unwrap_err();
        assert!(matches!(err, Error::Misc(_)), "got {err:?}");
    }

    /// `read_struct_vec_nested_member` must decode the object-wise
    /// `[masked count][u16 0x000A][i32 n][per-element frames]` block written
    /// by `write_struct_vec_nested_member` (empty and non-empty), and reject
    /// a corrupt stream (bad outer count).
    #[test]
    fn read_struct_vec_nested_member_roundtrips_and_rejects_corruption() {
        // empty vector
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        w.write_struct_vec_nested_member(&Vec::<SimpleNested>::new())
            .unwrap();
        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let got = r
            .read_struct_vec_nested_member(|r| {
                Ok(SimpleNested {
                    code: r.read_i32()?,
                    pt: r.read_f32()?,
                })
            })
            .unwrap();
        assert!(got.is_empty());
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");

        // two elements
        let elems = [
            SimpleNested { code: 7, pt: 1.5 },
            SimpleNested {
                code: -1,
                pt: f32::MAX,
            },
        ];
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        w.write_struct_vec_nested_member(&elems).unwrap();
        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let got = r
            .read_struct_vec_nested_member(|r| {
                Ok(SimpleNested {
                    code: r.read_i32()?,
                    pt: r.read_f32()?,
                })
            })
            .unwrap();
        assert_eq!(got, elems.to_vec());
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");

        // corrupt the outer count: the read must fail.
        let mut bad = bytes.clone();
        bad[2] ^= 0x01;
        let mut r = RBuffer::new(&bad, 0);
        let err = r
            .read_struct_vec_nested_member(|r| {
                Ok(SimpleNested {
                    code: r.read_i32()?,
                    pt: r.read_f32()?,
                })
            })
            .unwrap_err();
        assert!(matches!(err, Error::Misc(_)), "got {err:?}");
    }

    /// `skip_version` must return an `Err(Error::Misc)` instead of an
    /// `unimplemented!()` panic when the class version is `<= 1` and the
    /// class is known (unsupported legacy framing).
    #[test]
    fn skip_version_unsupported_returns_error() {
        // version 1 (i16 BE = 0x0001) with a non-empty class name
        let mut r = RBuffer::new(&[0x00, 0x01], 0);
        let err = r.skip_version("TClass").unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // version 0 likewise
        let mut r = RBuffer::new(&[0x00, 0x00], 0);
        let err = r.skip_version("TClass").unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// `skip_version` still accepts the supported framings:
    /// version > 1 with any class, and any version with an empty class name.
    #[test]
    fn skip_version_supported_ok() {
        // version 2 with a non-empty class
        let mut r = RBuffer::new(&[0x00, 0x02], 0);
        r.skip_version("TClass").unwrap();

        // version 0 with an empty class
        let mut r = RBuffer::new(&[0x00, 0x00], 0);
        r.skip_version("").unwrap();

        // version 1 with an empty class: accepted (the class-less
        // legacy framing needs no version handling), consuming only the
        // 2-byte version field.
        let mut r = RBuffer::new(&[0x00, 0x01], 0);
        r.skip_version("").unwrap();
        assert_eq!(r.pos(), 2);

        // Only a NEGATIVE i16 version (high bit set, e.g. 0xC000 = -16384)
        // makes ((version as i64) & kByteCountMask) non-zero: bit 30 of the
        // sign-extended i64 comes from the i16 high bit. Two extra u16 are
        // then consumed (6 bytes total), and an empty class keeps the
        // (version > 1) check satisfied. A positive version such as 0x4000
        // never sets bit 30 and takes the plain path above.
        let mut r = RBuffer::new(&[0xC0, 0x00, 0x01, 0x00, 0x2A, 0x00], 0);
        r.skip_version("").unwrap();
        assert_eq!(r.pos(), 6);
    }

    /// A version-0 `kNewClassTag` object-any tag (no byte-count mask, hence
    /// no version field) is not supported and must return an `Err` instead of
    /// hitting a `todo!()`.
    #[test]
    fn read_object_any_version0_new_class_returns_error() {
        // kNewClassTag = 0xFFFFFFFF, no byte count => vers == 0
        let mut buf = Vec::new();
        buf.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        buf.extend_from_slice(b"TObjString\0");
        // minimal TObjString payload: [u32 byte count][i16 version 1][u8 len][bytes]
        buf.extend_from_slice(&5u32.to_be_bytes());
        buf.extend_from_slice(&1i16.to_be_bytes());
        buf.push(2);
        buf.extend_from_slice(b"hi");

        let mut r = RBuffer::new(&buf, 0);
        let err = r.read_object_any_into().unwrap_err();
        assert!(
            matches!(err, Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }
}
