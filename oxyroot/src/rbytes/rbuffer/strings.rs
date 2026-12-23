use crate::rbytes::Error;
use crate::rbytes::Result;
use crate::rbytes::consts::kByteCountMask;
use std::str::from_utf8;

use super::RBuffer;

impl<'a> RBuffer<'a> {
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
            return Err(Error::Format(format!(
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
            return Err(Error::Format(format!(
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
            return Err(Error::Format(format!(
                "rbytes: read_struct_nested_member: expected class version 1, got {version}"
            )));
        }

        let value = decode(self)?;

        // The masked count must cover exactly the nested block consumed
        // (version field + the nested member sequence).
        let consumed = self.r.c - beg;
        if consumed != cnt {
            return Err(Error::Format(format!(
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
            return Err(Error::Format(format!(
                "rbytes: read_stl_vec_header: expected version 0x000A, got {version:04x}"
            )));
        }

        let n = self.read_i32()?;
        if n < 0 {
            return Err(Error::Format(format!(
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
            return Err(Error::Format(format!(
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
}
