use crate::rbytes::consts::{kByteCountMask, kClassMask, kMapOffset, kNewClassTag, kNullTag};
use crate::rbytes::rbuffer::RBufferRefsItem::Func;
use crate::rbytes::Error;
use crate::rbytes::Error::Misc;
use crate::rbytes::Result;
use crate::rbytes::{Header, StreamerInfoContext, Unmarshaler, UnmarshalerInto};
use crate::rtypes;
use crate::rtypes::factory::FactoryBuilderValue;
use crate::rtypes::FactoryItemRead;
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
                    _beg,
                    true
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
                _beg,
                cname
            );
            trace!(
                ";rbuffer.ReadObjectAny.a{}.kNewClassTag.vers: {}",
                _beg,
                vers
            );

            // trace!("cname = {}", cname);
            let fct = rtypes::FACTORY.get(cname)?;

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
                todo!()
            }

            let mut obj: Box<dyn rtypes::FactoryItemRead> = fct();

            let pos = self.pos();
            trace!(
                ";rbuffer.ReadObjectAny.a{}.kNewClassTag.pos_before_object: {}",
                _beg,
                pos
            );

            // obj.unmarshal(self);
            self.read_boxed_object(&mut obj)?;

            if vers > 0 {

                // self.refs.insert(beg + kMapOffset, Obj(&obj));
                // todo!()
            } else {
                todo!()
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
                Some(fct) => fct,
                None => {
                    return Err(Misc(format!(
                        "rbytes: unknown factory reference tag {}",
                        uref
                    )));
                }
            };

            // let fct = if let Func(fct) = fct {
            //     fct
            // } else {
            //     unimplemented!()
            // };

            let Func(fct) = fct;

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

        unimplemented!("version <= 1 && !class.is_empty()");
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
}
