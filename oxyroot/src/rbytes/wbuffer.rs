use crate::Marshaler;
use crate::rbytes::consts::{
    K_MAX_MAP_COUNT, kByteCountMask, kClassMask, kMapOffset, kNewClassTag,
};
use crate::rbytes::error::Error;
use crate::rbytes::{Header, Result};
use crate::rtypes::factory::FactoryItemWrite;
use log::trace;
use std::collections::HashMap;

#[derive(Default, Debug)]
struct Wbuff {
    p: Vec<u8>,
    c: usize,
}

impl Wbuff {
    fn write_array_u8(&mut self, p0: &[u8]) -> Result<()> {
        self.p.extend_from_slice(p0);
        self.c += p0.len();
        Ok(())
    }

    fn write_in_place(&mut self, p0: &[u8], pos: usize) -> Result<()> {
        assert!(pos + p0.len() <= self.p.len());
        self.p[pos..pos + p0.len()].copy_from_slice(p0);
        Ok(())
    }
}

/// Typed key for object reference tracking, separating the two distinct
/// numeric key domains so they can never collide silently:
/// - [`RefKey::Ptr`]: raw memory addresses of objects on the heap
///   (`std::ptr::addr_of!(..) as usize`), used by tree/branch/IO writing.
/// - [`RefKey::Id`]: synthetic atomic IDs from `rdict::streamers::db::ID`
///   (`AtomicUsize`), used when serializing streamers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RefKey {
    Ptr(usize),
    Id(usize),
}

#[derive(Debug)]
pub struct WBuffer {
    w: Wbuff,
    offset: u32,
    refs_p: HashMap<RefKey, i64>, // refs: HashMap<i64, crate::rbytes::rbuffer::RBufferRefsItem>,
    refs_s: HashMap<String, i64>, // refs: HashMap<i64, crate::rbytes::rbuffer::RBufferRefsItem>,
}

/// Encode a byte count the ROOT 6.32.24 way: `(cnt as u32) | kByteCountMask`,
/// refusing any count ROOT itself would refuse.
///
/// ROOT 6.32.24's `TBufferFile::SetByteCount` (`io/io/src/TBufferFile.cxx`)
/// writes `cnt | kByteCountMask` but raises an error when
/// `cnt >= kMaxMapCount` (`0x3FFFFFFE`, TBufferFile.cxx:53 and :352), because
/// the 30-bit count field would otherwise overflow into the `kByteCountMask`
/// bit and silently corrupt the header. This pure helper makes that rejection
/// explicit so no oversized record can ever be written.
pub(crate) fn encode_byte_count(cnt: usize) -> Result<u32> {
    if cnt >= K_MAX_MAP_COUNT {
        return Err(Error::Misc(format!(
            "encode_byte_count: byte count {cnt} >= K_MAX_MAP_COUNT {:?} (ROOT TBufferFile::SetByteCount kMaxMapCount bound)",
            K_MAX_MAP_COUNT
        )));
    }
    Ok((cnt as u32) | kByteCountMask as u32)
}

impl WBuffer {
    pub(crate) fn write_array_u8(&mut self, p0: &[u8]) -> Result<()> {
        self.w.write_array_u8(p0)
    }

    pub(crate) fn offset(&self) -> u32 {
        self.offset
    }

    pub(crate) fn write_i32(&mut self, p0: i32) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_i64(&mut self, p0: i64) -> Result<()> {
        let p0 = p0 as u64;
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_u32(&mut self, p0: u32) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_u64(&mut self, p0: u64) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_f32(&mut self, p0: f32) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_f64(&mut self, p0: f64) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_i16(&mut self, p0: i16) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_u16(&mut self, p0: u16) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_u8(&mut self, p0: u8) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_i8(&mut self, p0: i8) -> Result<()> {
        self.w.write_array_u8(&p0.to_be_bytes())
    }

    pub(crate) fn write_bool(&mut self, p0: bool) -> Result<()> {
        self.w.write_array_u8(&(p0 as u8).to_be_bytes())
    }

    pub(crate) fn write_array_i64(&mut self, p0: &[i64]) -> Result<()> {
        for v in p0 {
            self.write_i64(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_i32(&mut self, p0: &[i32]) -> Result<()> {
        for v in p0 {
            self.write_i32(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_i16(&mut self, p0: &[i16]) -> Result<()> {
        for v in p0 {
            self.write_i16(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_i8(&mut self, p0: &[i8]) -> Result<()> {
        for v in p0 {
            self.write_i8(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_u64(&mut self, p0: &[u64]) -> Result<()> {
        for v in p0 {
            self.write_u64(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_u32(&mut self, p0: &[u32]) -> Result<()> {
        for v in p0 {
            self.write_u32(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_array_u16(&mut self, p0: &[u16]) -> Result<()> {
        for v in p0 {
            self.write_u16(*v)?;
        }
        Ok(())
    }

    pub(crate) fn write_string(&mut self, p0: &str) -> Result<()> {
        let len = p0.len() as i32;
        let bytes = p0.as_bytes();
        if len < 255 {
            self.write_u8(len as u8)?;
            if len > 0 {
                self.write_array_u8(bytes)?;
            }
            return Ok(());
        }

        self.write_u8(255)?;
        self.write_u32(len as u32)?;
        self.write_array_u8(bytes)
    }

    /// Write one `std::string` data member of a flat custom struct, exactly as
    /// ROOT 6.40.06 frames it inside an unsplit `TBranchElement` basket entry
    /// (`TStreamerInfoActions` member-wise write of a `TStreamerSTLstring`
    /// element, verified empirically against a ROOT-written basket):
    ///
    /// ```text
    /// [masked u32 byte count of the string block][string block]
    /// ```
    ///
    /// where the string block is
    ///
    /// ```text
    /// [00][0A][length][raw UTF-8 bytes]
    /// ```
    ///
    /// * `00 0A` is the two-byte streamer marker prefix written in front of
    ///   every STL-string member (ROOT 6.40.06 empirical dump: every
    ///   `std::string` member of an unsplit struct entry is preceded by
    ///   `00 0A`),
    /// * `length` is a single byte when `len < 255`, or `0xFF` followed by a
    ///   4-byte big-endian `u32` when `len >= 255` (`TBufferFile::WriteString`
    ///   length encoding, `io/io/src/TBufferFile.cxx`),
    /// * the masked u32 count covers the WHOLE string block, `00 0A` included
    ///   (ROOT `TBufferFile::SetByteCount` / `WriteBuffer` semantics: the
    ///   count is the number of bytes written between the count field and the
    ///   next member).
    ///
    /// The raw bytes are written verbatim (no NUL terminator). This is the
    /// in-struct `std::string` framing; it is deliberately distinct from
    /// [`WBuffer::write_string`], which is the standalone `TLeafC` format.
    pub fn write_stl_string_member(&mut self, s: &str) -> Result<()> {
        let bytes = s.as_bytes();
        let len = bytes.len();

        // Length encoding of the string block (TBufferFile::WriteString):
        // one length byte for len < 255, or 0xFF + a 4-byte BE count.
        let len_prefix: &[u8] = if len < 255 {
            &[len as u8]
        } else {
            // 0xFF escape + u32 BE byte count.
            &[0xFFu8]
        };

        // The whole string block: marker `00 0A` + length prefix + raw bytes.
        // The length prefix is 1 byte for len < 255, or 5 bytes
        // (0xFF escape + 4-byte BE count) for len >= 255.
        let block_len = if len < 255 { 3 + len } else { 7 + len };

        // Masked u32 byte count covering the whole string block.
        let count = encode_byte_count(block_len)?;
        self.write_u32(count)?;

        // String block: `00 0A` marker, length prefix, raw bytes.
        self.write_u8(0)?;
        self.write_u8(0x0A)?;
        self.write_array_u8(len_prefix)?;
        if len >= 255 {
            self.write_u32(len as u32)?;
        }
        self.write_array_u8(bytes)
    }

    /// Write the in-struct `std::vector<T>` framing of a pre-encoded element
    /// body:
    ///
    /// ```text
    /// [masked u32 byte count][u16 version = 0x000A][i32 n_elems][body]
    /// ```
    ///
    /// where `n_elems` is the element count and `body` the raw big-endian
    /// element bytes (`n_elems * width` for fixed-width elements). The
    /// masked u32 count covers everything AFTER the count field:
    /// `version (2) + n_elems (4) + body` (ROOT `TBufferFile::SetByteCount`
    /// semantics). An EMPTY vector still writes the full header:
    /// `40 00 00 06 00 0A 00 00 00 00` (10 bytes).
    fn write_stl_vec_raw(&mut self, n_elems: usize, body: &[u8]) -> Result<()> {
        let count = encode_byte_count(2 + 4 + body.len())?;
        self.write_u32(count)?;
        self.write_u16(0x000A)?;
        self.write_i32(n_elems as i32)?;
        self.write_array_u8(body)
    }

    /// Write one `std::vector<T>` data member of a flat custom struct for
    /// the integer element widths, exactly as ROOT 6.40.06 frames it inside
    /// an unsplit `TBranchElement` basket entry (verified empirically
    /// against a ROOT-written probe file):
    ///
    /// ```text
    /// [masked u32 byte count][u16 version = 0x000A][i32 n_elems][n_elems * width raw BE elements]
    /// ```
    ///
    /// * the masked u32 count covers everything AFTER the count field:
    ///   `version (2) + n_elems (4) + n_elems * width`
    ///   (ROOT `TBufferFile::SetByteCount` semantics),
    /// * `00 0A` is the `TStreamerSTL` write version (10),
    /// * an EMPTY vector still writes the full header:
    ///   `40 00 00 06 00 0A 00 00 00 00` (10 bytes),
    /// * elements are raw big-endian `width`-byte values (the signed and
    ///   unsigned encodings are bit-identical).
    ///
    /// This is the in-struct `std::vector<T>` framing; it is deliberately
    /// distinct from the standalone [`Vec<T>` `Marshaler`](crate::rbytes)
    /// format (bare i32 count + elements, no header).
    pub fn write_stl_vec_i8(&mut self, v: &[i8]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// Unsigned twin of [`WBuffer::write_stl_vec_i8`]: identical framing,
    /// big-endian element bytes (bit-identical encoding).
    pub fn write_stl_vec_u8(&mut self, v: &[u8]) -> Result<()> {
        self.write_stl_vec_raw(v.len(), v)
    }

    /// See [`WBuffer::write_stl_vec_i8`]; `width` = 2.
    pub fn write_stl_vec_i16(&mut self, v: &[i16]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// Unsigned twin of [`WBuffer::write_stl_vec_i16`].
    pub fn write_stl_vec_u16(&mut self, v: &[u16]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// See [`WBuffer::write_stl_vec_i8`]; `width` = 4.
    pub fn write_stl_vec_i32(&mut self, v: &[i32]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// Unsigned twin of [`WBuffer::write_stl_vec_i32`].
    pub fn write_stl_vec_u32(&mut self, v: &[u32]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// See [`WBuffer::write_stl_vec_i8`]; `width` = 8.
    pub fn write_stl_vec_i64(&mut self, v: &[i64]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// Unsigned twin of [`WBuffer::write_stl_vec_i64`].
    pub fn write_stl_vec_u64(&mut self, v: &[u64]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// See [`WBuffer::write_stl_vec_i8`]; `width` = 4 (float).
    pub fn write_stl_vec_f32(&mut self, v: &[f32]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// See [`WBuffer::write_stl_vec_i8`]; `width` = 8 (double).
    pub fn write_stl_vec_f64(&mut self, v: &[f64]) -> Result<()> {
        let bytes = v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// See [`WBuffer::write_stl_vec_i8`]; `bool` elements are ONE byte each
    /// (`00`/`01`), NOT bit-packed (verified against the ROOT 6.40.06 probe:
    /// a `vector<bool>` of 2 elements has the body `01 01`).
    pub fn write_stl_vec_bool(&mut self, v: &[bool]) -> Result<()> {
        let bytes = v.iter().map(|&b| b as u8).collect::<Vec<u8>>();
        self.write_stl_vec_raw(v.len(), &bytes)
    }

    /// Write one `std::vector<std::string>` data member of a flat custom
    /// struct, exactly as ROOT 6.40.06 frames it (verified empirically):
    ///
    /// ```text
    /// [masked u32 byte count][u16 version = 0x000A][i32 n_elems][per-element WriteStdString]
    /// ```
    ///
    /// where each element is the bare `TBufferFile::WriteStdString` framing
    /// (`[u8 length]` for `len < 255`, or `[0xFF][i32 BE length]`, then the
    /// raw UTF-8 bytes) with NO per-element `00 0A` header (the `00 0A`
    /// appears ONCE, as the vector's version field). This is deliberately
    /// distinct from [`WBuffer::write_stl_string_member`] (a bare
    /// `std::string` member carries its own `00 0A` marker).
    pub fn write_stl_vec_string(&mut self, v: &[String]) -> Result<()> {
        // Element blocks first (to compute the count), then the header.
        let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(v.len());
        for s in v {
            let bytes = s.as_bytes();
            let len = bytes.len();
            let mut block = Vec::with_capacity(if len < 255 { 1 + len } else { 5 + len });
            if len < 255 {
                block.push(len as u8);
            } else {
                block.push(0xFF);
                block.extend_from_slice(&(len as u32).to_be_bytes());
            }
            block.extend_from_slice(bytes);
            blocks.push(block);
        }
        // The byte count covers the whole block AFTER the count field:
        // version (2) + element count (4) + all string blocks.
        let body: usize = blocks.iter().map(|b| b.len()).sum();
        let count = encode_byte_count(2 + 4 + body)?;
        self.write_u32(count)?;
        self.write_u16(0x000A)?;
        self.write_i32(v.len() as i32)?;
        for b in blocks {
            self.write_array_u8(&b)?;
        }
        Ok(())
    }

    /// Write one nested custom struct data member (Lot 6a), exactly as ROOT
    /// 6.32.24 / 6.40.06 frame a `kAny` (`TStreamerObjectAny`) member inside
    /// an unsplit `TBranchElement` basket entry.
    ///
    /// ROOT's member-wise write path for a `kAny` element is
    /// `TStreamerInfoActions::GenericWriteAction` ->
    /// `TStreamerInfo::WriteBufferAux` (`kObject`/`kAny` case,
    /// `io/io/src/TStreamerInfoWriteBuffer.cxx:626`) ->
    /// `TBufferFile::WriteFastArray(void*, cl, n)`
    /// (`io/io/src/TBufferFile.cxx:2340`) -> `TClass::Streamer` ->
    /// `TBufferFile::WriteClassBuffer` (`io/io/src/TBufferFile.cxx:3620`),
    /// which wraps the object-wise member sequence in a version + byte-count
    /// frame:
    ///
    /// ```text
    /// [masked u32 byte count][i16 class version][nested struct's bare member sequence]
    /// ```
    ///
    /// where the class version is written by `WriteVersion(cl)`
    /// (`io/io/src/TBufferFile.cxx:3083`): for a foreign class whose
    /// `GetClassVersion()` is 1 (the value oxyroot's struct streamer records
    /// carry — verified for a ROOT-dictionary-built foreign struct), the
    /// version is `<= 1` but the class is NOT foreign in the ROOT sense once
    /// its streamer info is on file, so the plain `i16` class version `1` is
    /// written (`*this << version`, 2 bytes); the masked u32 count covers
    /// everything AFTER the count field (`version (2) + the nested member
    /// sequence`, ROOT `SetByteCount` semantics). The exact byte layout is
    /// pinned empirically by the differential ROOT tests in
    /// `oxyroot/tests/104_root_diff_write.rs` (ROOT reads the file back and
    /// verifies every nested value with zero warnings).
    ///
    /// The nested member sequence is produced by `nested.marshal(w)` — the
    /// same bare raw-member encoding as a top-level struct entry (primitives
    /// big-endian, `String` / `Vec<T>` members through the in-struct STL
    /// framing) — so the helper is uniformly recursive: a nested struct whose
    /// own fields are nested structs writes the same frame per level.
    pub fn write_struct_nested_member(&mut self, nested: &impl Marshaler) -> Result<()> {
        let beg = self.pos();
        // Placeholder for the masked u32 count (patched by set_header).
        self.write_u32(0)?;
        // Class version of the nested struct (ROOT WriteVersion: plain i16
        // for a version-1 foreign struct with an on-file streamer info).
        self.write_i16(1)?;
        nested.marshal(self)?;
        self.set_header_at(beg).map(|_| ())
    }

    /// Write one `[Inner; N]` fixed-size array of custom struct data member
    /// (Lot 6b), exactly as ROOT 6.32.24 / 6.40.06 frame an array `kAny`
    /// (`TStreamerObjectAny`, `fType = kOffsetL + kAny` = 82) member inside
    /// an unsplit `TBranchElement` basket entry (verified empirically against
    /// the ROOT-written probe file: the two element frames of a
    /// `fixed[Inner; 2]` member are CONSECUTIVE per-element
    /// `WriteClassBuffer` frames, with NO outer array frame and no extra
    /// wrapper).
    ///
    /// Each element is written through [`WBuffer::write_struct_nested_member`]
    /// (the proven Lot 6a framing `[masked u32 count][i16 class version = 1]
    /// [nested member sequence]`), so a nested struct whose own fields are
    /// nested structs is handled uniformly at every array element.
    pub fn write_struct_nested_array_member(&mut self, elements: &[impl Marshaler]) -> Result<()> {
        for e in elements {
            self.write_struct_nested_member(e)?;
        }
        Ok(())
    }

    /// Write one `std::vector<Inner>` data member of custom struct elements
    /// (Lot 6b), exactly as ROOT 6.40.06 frames an object-wise `std::vector`
    /// member inside an unsplit `TBranchElement` basket entry:
    ///
    /// ```text
    /// [masked u32 byte count][u16 version = 0x000A][i32 n_elems][per-element WriteClassBuffer frames]
    /// ```
    ///
    /// where each element is the same `[masked u32 count][i16 class version
    /// = 1][member sequence]` frame as [`WBuffer::write_struct_nested_member`]
    /// (ROOT read path: `ReadSTL` with the `kStreamedMemberWise` bit CLEAR ->
    /// `ReadFastArray` -> per-element `ReadClassBuffer` -> `ReadVersion` ->
    /// object-wise member read; oxyroot deliberately writes the OBJECT-WISE
    /// `0x000A` framing, NOT ROOT's default member-wise `0x400A`, whose
    /// per-element member framing carries a 4-byte quirk and requires the
    /// collection-proxy machinery).
    ///
    /// The masked u32 count covers everything AFTER the count field:
    /// `version (2) + n (4) + all element frames` (ROOT `SetByteCount`
    /// semantics); an EMPTY vector still writes the full 10-byte header.
    pub fn write_struct_vec_nested_member(&mut self, v: &[impl Marshaler]) -> Result<()> {
        // Element frames first (to compute the byte count), then the header.
        let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(v.len());
        for e in v {
            let mut w = WBuffer::new(0);
            w.write_struct_nested_member(e)?;
            blocks.push(w.buffer());
        }
        let body: usize = blocks.iter().map(|b| b.len()).sum();
        // The byte count covers the whole block AFTER the count field:
        // version (2) + element count (4) + all element frames.
        let count = encode_byte_count(2 + 4 + body)?;
        self.write_u32(count)?;
        self.write_u16(0x000A)?;
        self.write_i32(v.len() as i32)?;
        for b in blocks {
            self.write_array_u8(&b)?;
        }
        Ok(())
    }

    /// Patch the masked u32 byte count at `pos` so it covers every byte
    /// written between `pos + 4` and the current position (ROOT
    /// `SetByteCount` semantics), and return the number of bytes written.
    fn set_header_at(&mut self, pos: i64) -> Result<i64> {
        let hdr = Header {
            _name: String::new(),
            pos,
            vers: 0,
            ..Default::default()
        };
        self.set_header(hdr)
    }

    pub(crate) fn write_header(&mut self, class: &str, vers: i16) -> crate::rbytes::Result<Header> {
        let hdr = Header {
            _name: String::from(class),
            pos: self.pos(),
            vers,
            ..Default::default()
        };
        self.write_u32(0)?;
        self.write_u16(vers as u16)?;
        Ok(hdr)
    }

    pub(crate) fn set_header(&mut self, hdr: Header) -> Result<i64> {
        let cur = self.pos();
        // trace!(";WBuffer.set_header.{cur}.cur:{:?}", cur);

        // trace!(";WBuffer.set_header.{cur}.hdr.pos:{:?}", hdr.pos);
        let cnt = cur - hdr.pos - 4;
        // ROOT 6.32.24 (`TBufferFile::SetByteCount`, TBufferFile.cxx:325-355)
        // rejects any byte count `cnt >= kMaxMapCount`; guard the same way so
        // an oversized record can never silently truncate or corrupt
        // `kByteCountMask`.
        let cnt_usize = usize::try_from(cnt).map_err(|e| {
            Error::Misc(format!(
                "WBuffer.set_header: negative byte count {cnt}: {e}"
            ))
        })?;
        let cnt_u32 = encode_byte_count(cnt_usize)
            .map_err(|e| Error::Misc(format!("WBuffer.set_header: byte count {cnt}: {e}")))?;
        let w = cnt_u32.to_be_bytes();
        self.write_in_place(&w, hdr.pos as usize)?;
        // trace!(";WBuffer.set_header.{cur}.buf:{:?}", self.p());
        Ok(cnt + 4)
    }

    pub(crate) fn write_in_place(&mut self, p0: &[u8], pos: usize) -> Result<()> {
        let pos = pos - self.offset as usize;
        self.w.write_in_place(p0, pos)
    }

    pub(crate) fn write_object_nil(&mut self) -> Result<i64> {
        self.write_u32(0)?;
        Ok(0)
    }

    pub(crate) fn write_object_any(
        &mut self,
        obj: &(dyn FactoryItemWrite + '_),
        addr: RefKey,
    ) -> Result<i64> {
        let beg = self.pos();
        let len = self.w.p.len().saturating_sub(1);
        trace!(
            ";WBuffer.write_object_any.a{beg}.buf.value:{:?}",
            &self.p()[len..]
        );
        let pos = self.pos();
        self.write_i32(0)?;
        trace!(";WBuffer.write_object_any.a{beg}.addr:{:?}", addr);
        let bcnt = self.write_class(pos, obj, addr)?;
        trace!(";WBuffer.write_object_any.a{beg}.bcnt:{:?}", bcnt);
        trace!(
            ";WBuffer.write_object_any.a{beg}.buf.value:{:?}",
            &self.p()[len..]
        );
        let end = self.pos();
        trace!(";WBuffer.write_object_any.a{beg}.end:{:?}", end);
        trace!(";WBuffer.write_object_any.a{beg}.wpos:{:?}", pos);
        self.write_in_place(&(bcnt as u32).to_be_bytes(), pos as usize)?;
        trace!(
            ";WBuffer.write_object_any.a{beg}.buf.value:{:?}",
            &self.p()[len..]
        );
        trace!(
            ";WBuffer.write_object_any.a{beg}.buf.len:{:?}",
            self.p()[len..].len()
        );
        trace!(
            ";WBuffer.write_object_any.a{beg}.buf.total_len:{:?}",
            self.p().len()
        );
        Ok(self.pos() - beg)
    }

    pub(crate) fn len(&self) -> usize {
        self.w.p.len()
    }

    pub(crate) fn write_class(
        &mut self,
        beg: i64,
        obj: &dyn FactoryItemWrite,
        addr: RefKey,
    ) -> Result<i64> {
        let len = self.w.p.len().saturating_sub(1);
        let class = obj.class();
        let start = self.pos();
        trace!(";WBuffer.write_class.begs:{:?}", beg);
        trace!(";WBuffer.write_class.a{beg}.class:{:?}", class);

        trace!(";WBuffer.write_class.a{beg}.addr:{:?}", addr);

        if let Some(ref64) = self.refs_p.get(&addr) {
            trace!(";WBuffer.write_class.a{beg}.ref64:{:?}", ref64);
            trace!(";WBuffer.write_class.a{beg}.ref64_by_ptr:{:?}", true);
            self.write_u32(*ref64 as u32)?;
            let bcnt = self.pos() - start;
            trace!(";WBuffer.write_class.a{beg}.bcnt:{:?}", bcnt);
            Ok(bcnt | kByteCountMask)
        } else if let Some(ref64) = self.refs_s.get(class) {
            trace!(";WBuffer.write_class.a{beg}.ref64_by_class:{:?}", true);
            self.write_u32(*ref64 as u32 | kClassMask as u32)?;
            trace!(
                ";WBuffer.write_class.a{beg}.pos.before_marshall:{:?}",
                self.pos()
            );
            obj.marshal(self)?;
            trace!(
                ";WBuffer.write_class.a{beg}.pos.after_marshall:{:?}",
                self.pos()
            );
            self.refs_p.insert(addr, beg + kMapOffset);
            let bcnt = self.pos() - start;
            let bcnt = bcnt | kByteCountMask;
            trace!(";WBuffer.write_class.a{beg}.bcnt:{:?}", bcnt);
            Ok(bcnt)
        } else {
            self.write_u32(kNewClassTag.try_into()?)?;
            trace!(
                ";WBuffer.write_class.a{beg}.buf.value:{:?}",
                &self.p()[len..]
            );
            self.write_cstring(class)?;
            trace!(
                ";WBuffer.write_class.a{beg}.buf.value:{:?}",
                &self.p()[len..]
            );
            let val = (start + kMapOffset) | kClassMask;
            trace!(";WBuffer.write_class.a{beg}.class_value:{:?}", val);

            self.refs_s.insert(class.to_string(), val);
            trace!(
                ";WBuffer.write_class.a{beg}.obj_value:{:?}",
                beg + kMapOffset
            );
            self.refs_p.insert(addr, beg + kMapOffset);
            obj.marshal(self)?;
            let bcnt = self.pos() - start;
            let bcnt = bcnt | kByteCountMask;
            trace!(";WBuffer.write_class.a{beg}.bcnt:{:?}", bcnt);
            Ok(bcnt)
        }
    }

    pub(crate) fn write_cstring(&mut self, p0: &str) -> Result<()> {
        self.write_array_u8(p0.as_bytes())?;
        self.write_u8(0)
    }

    pub(crate) fn write_object(&mut self, obj: &impl Marshaler) -> Result<i64> {
        let beg = self.pos();
        let len = self.w.p.len();
        trace!(
            ";WBuffer.write_object.a{beg}.buf.value:{:?}",
            &self.p()[len..]
        );
        obj.marshal(self)
    }
    pub(crate) fn write_object_box(&mut self, obj: impl Marshaler) -> Result<i64> {
        obj.marshal(self)
    }

    pub(crate) fn clear(&mut self) {
        self.w.p.clear();
        self.w.c = 0;
    }

    /// Truncate the buffer to `new_len` bytes (Lot 7b split writing): drop
    /// every byte beyond `new_len`, keeping the prefix.
    ///
    /// `pos()` is derived from the byte counter (`Wbuff.c`), so the counter
    /// must be moved to `new_len` as well; panicking on `new_len > len()`
    /// keeps a programming error loud instead of silently extending the
    /// buffer with uninitialized bytes.
    pub(crate) fn truncate(&mut self, new_len: usize) {
        assert!(
            new_len <= self.w.p.len(),
            "WBuffer::truncate: new_len {new_len} > len {}",
            self.w.p.len()
        );
        self.w.p.truncate(new_len);
        self.w.c = new_len;
    }
}

impl WBuffer {
    pub fn new(offset: u32) -> Self {
        WBuffer {
            w: Wbuff::default(),
            offset,
            refs_p: HashMap::new(),
            refs_s: HashMap::new(),
        }
    }

    pub fn with_size(offset: u32, size: usize) -> Self {
        let mut w = WBuffer {
            w: Wbuff {
                p: Vec::with_capacity(size),
                c: 0,
            },
            offset,
            refs_p: HashMap::new(),
            refs_s: HashMap::new(),
        };
        w.w.p.resize(size, 0);
        w
    }

    pub fn buffer(self) -> Vec<u8> {
        self.w.p
    }
    pub(crate) fn p(&self) -> &Vec<u8> {
        &self.w.p
    }

    pub fn pos(&self) -> i64 {
        self.w.c as i64 + self.offset as i64
    }
}

#[cfg(test)]
mod tests {
    use super::{RefKey, WBuffer, encode_byte_count};
    use crate::Marshaler;
    use crate::rbytes::consts::{K_MAX_MAP_COUNT, kByteCountMask};
    use crate::rbytes::{Error, RVersioner, Result};
    use crate::root::traits::{Named, Object};

    struct EmptyObj;

    impl Object for EmptyObj {
        fn class(&self) -> &'_ str {
            "TEmptyObj"
        }
    }

    impl Named for EmptyObj {
        fn name(&self) -> &'_ str {
            "empty"
        }
        fn title(&self) -> &'_ str {
            ""
        }
    }

    impl RVersioner for EmptyObj {
        fn rversion(&self) -> i16 {
            1
        }
    }

    impl Marshaler for EmptyObj {
        fn marshal(&self, _w: &mut WBuffer) -> Result<i64> {
            Ok(0)
        }
    }

    #[test]
    fn write_object_any_on_empty_buffer_does_not_underflow() {
        // the trace-logging slice start used to be computed as `self.w.p.len() - 1`,
        // which underflows (and panics in debug builds) on an empty buffer.
        let mut w = WBuffer::new(0);
        let obj = EmptyObj;
        let _n = w.write_object_any(&obj, RefKey::Ptr(0x1234));
    }

    #[test]
    fn write_class_on_empty_buffer_does_not_underflow() {
        let mut w = WBuffer::new(0);
        let obj = EmptyObj;
        let _bcnt = w.write_class(0, &obj, RefKey::Ptr(0x5678));
    }

    /// `RefKey::Ptr(v)` and `RefKey::Id(v)` with the same numeric value `v`
    /// must be stored and resolved as two distinct reference offsets: the
    /// raw-pointer key space and the synthetic-atomic-ID key space can never
    /// collide silently.
    #[test]
    fn refkey_ptr_and_id_with_same_value_do_not_collide() -> Result<()> {
        let mut w = WBuffer::new(0);
        let obj = EmptyObj;
        const V: usize = 0xabcd;

        // register a pointer reference (beg = object start, before any header)
        let _bcnt = w.write_class(1, &obj, RefKey::Ptr(V));
        // register an ID reference with the exact same numeric value, but a
        // different object start offset (beg = 2)
        let _bcnt2 = w.write_class(2, &obj, RefKey::Id(V));

        // both keys coexist in refs_p as distinct entries
        assert_eq!(w.refs_p.len(), 2);
        let off_ptr = w.refs_p[&RefKey::Ptr(V)];
        let off_id = w.refs_p[&RefKey::Id(V)];

        // they resolve to different offsets: the equal numeric value V in the
        // two key domains did not collide (one entry would have been
        // overwritten, leaving refs_p.len() == 1)
        assert_ne!(off_ptr, off_id);
        assert_eq!(off_ptr, 1 + crate::rbytes::consts::kMapOffset);
        assert_eq!(off_id, 2 + crate::rbytes::consts::kMapOffset);

        Ok(())
    }

    /// Valid byte counts (0 and typical record sizes) encode to
    /// `(cnt as u32) | kByteCountMask`, setting the mask bit without
    /// corrupting the lower 30 bits.
    #[test]
    fn encode_byte_count_valid_counts_set_mask_bit_only() {
        for cnt in [0usize, 1, 4, 0xFF, 1024, 0x1234_5678] {
            assert!(cnt < K_MAX_MAP_COUNT);
            let encoded = encode_byte_count(cnt).expect("valid count must encode");
            assert_eq!(
                encoded,
                (cnt as u32) | kByteCountMask as u32,
                "encoding of {cnt}"
            );
            // the mask bit is set and the lower 30 bits carry the exact count
            assert_eq!(encoded & kByteCountMask as u32, kByteCountMask as u32);
            assert_eq!(encoded & !kByteCountMask as u32, cnt as u32);
        }
    }

    /// The exact maximum allowed count (`K_MAX_MAP_COUNT - 1`) encodes;
    /// ROOT rejects `cnt >= kMaxMapCount` (TBufferFile.cxx:352), so
    /// `K_MAX_MAP_COUNT` itself — the first disallowed value — must error.
    #[test]
    fn encode_byte_count_boundary_matches_root_ge_comparison() {
        // last allowed value: encodes without touching the mask bit
        let max_ok =
            encode_byte_count(K_MAX_MAP_COUNT - 1).expect("K_MAX_MAP_COUNT - 1 is allowed");
        assert_eq!(
            max_ok,
            ((K_MAX_MAP_COUNT - 1) as u32) | kByteCountMask as u32
        );
        // first disallowed value: rejected (ROOT's bound is `>=`, not `>`)
        assert!(matches!(
            encode_byte_count(K_MAX_MAP_COUNT),
            Err(Error::Misc(_))
        ));
        assert!(matches!(
            encode_byte_count(K_MAX_MAP_COUNT + 1),
            Err(Error::Misc(_))
        ));
    }

    /// Counts beyond the 32-bit word are rejected before any truncation can
    /// happen, without allocating anything near their size.
    #[test]
    fn encode_byte_count_rejects_huge_counts_without_truncation() {
        assert!(matches!(
            encode_byte_count(u32::MAX as usize),
            Err(Error::Misc(_))
        ));
        assert!(matches!(encode_byte_count(usize::MAX), Err(Error::Misc(_))));
    }

    /// `set_header` rejects a negative byte count (a `hdr.pos` ahead of the
    /// write position) instead of wrapping it into a corrupt `kByteCountMask`
    /// header.
    #[test]
    fn set_header_rejects_negative_byte_count() {
        let mut w = WBuffer::with_size(0, 64);
        // write a placeholder header at pos 0, then move *backwards* so that
        // `cur - hdr.pos - 4` is negative.
        let mut hdr = w.write_header("TFoo", 1).unwrap();
        // shrink the current position by hand to simulate an out-of-order
        // set_header (negative count): pos() is derived from `Wbuff.c`.
        w.w.c = 0;
        hdr.pos = 16; // pretend the header lives at offset 16
        let r = w.set_header(hdr);
        assert!(matches!(r, Err(Error::Misc(_))), "got {r:?}");
    }

    /// `write_stl_string_member` must emit the ROOT 6.40.06 in-struct
    /// `std::string` framing, verified byte-for-byte against a ROOT-written
    /// basket (compression 0, `frame.root`, decoded in the investigation):
    ///
    /// * `"hi"` (len 2) -> `40 00 00 05 00 0A 02 68 69` (masked count 5 =
    ///   the whole `00 0A 02 68 69` block, one length byte, no NUL),
    /// * `""` (empty) -> `40 00 00 03 00 0A 00` (count 3),
    /// * a 300-byte string (len > 254) -> count `40 00 01 33` (307 = 2 + 5 +
    ///   300), `00 0A FF 00 00 01 2C` then the raw bytes.
    #[test]
    fn write_stl_string_member_matches_root_6_40_06_framing() {
        let long_expected: Vec<u8> = [
            &[
                0x40, 0x00, 0x01, 0x33, 0x00, 0x0A, 0xFF, 0x00, 0x00, 0x01, 0x2C,
            ][..],
            &[b'x'; 300][..],
        ]
        .concat();
        let long_s = "x".repeat(300);

        let cases: [(&str, &[u8]); 3] = [
            (
                "hi",
                &[0x40, 0x00, 0x00, 0x05, 0x00, 0x0A, 0x02, b'h', b'i'],
            ),
            ("", &[0x40, 0x00, 0x00, 0x03, 0x00, 0x0A, 0x00]),
            (&long_s, &long_expected),
        ];

        for (s, expected) in cases {
            let mut w = WBuffer::new(0);
            w.write_stl_string_member(s).expect("write");
            let bytes = w.buffer();
            assert_eq!(
                bytes.as_slice(),
                expected,
                "framing of {:?}",
                &s[..s.len().min(8)]
            );
        }
    }

    /// The masked u32 count written by `write_stl_string_member` must cover
    /// exactly the string block that follows (marker + length prefix + raw
    /// bytes) — including the `00 0A` marker — for every length class
    /// (empty, short, exactly-255 boundary, long, multi-byte UTF-8).
    #[test]
    fn write_stl_string_member_count_covers_whole_block() {
        let cases: [&str; 5] = ["", "h", &"a".repeat(254), &"a".repeat(255), "héllo 🚀"];

        for s in cases {
            let mut w = WBuffer::new(0);
            w.write_stl_string_member(s).expect("write");
            let bytes = w.buffer();

            let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            // mask bit set, lower 30 bits = block length
            assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
            let cnt = (count & !kByteCountMask as u32) as usize;
            assert_eq!(
                cnt,
                bytes.len() - 4,
                "count must cover the whole block for {:?}",
                &s[..s.len().min(8)]
            );
            // the block starts with the 00 0A marker
            assert_eq!(&bytes[4..6], &[0x00, 0x0A]);
        }
    }

    /// The `write_stl_vec_*` helpers must emit the ROOT 6.40.06 in-struct
    /// `std::vector<T>` framing byte-for-byte, verified against the ROOT-written
    /// `ProbeAll` probe file (compression 0, unsplit branch):
    ///
    /// * an empty `vector<int>` -> `40 00 00 06 00 0A 00 00 00 00` (10 bytes:
    ///   masked count 6 = version (2) + n (4), version `00 0A`, n = 0),
    /// * a 3-element `vector<int>` `[1, -2, 3]` -> masked count 0x12 (18 = 2 +
    ///   4 + 12), `00 0A`, n = 3, then 12 raw BE bytes,
    /// * a 2-element `vector<bool>` `[true, true]` -> masked count 0x08 (8 = 2
    ///   + 4 + 2), `00 0A`, n = 2, body `01 01` (ONE byte per element, NOT
    ///     bit-packed),
    /// * `vector<string>` `["hi", ""]` -> masked count 0x0A (10 = 2 + 4 + 3 +
    ///   1), `00 0A`, n = 2, then the bare `WriteStdString` blocks `02 68 69`
    ///   and `00` (NO per-element `00 0A`).
    #[test]
    fn write_stl_vec_helpers_match_root_6_40_06_framing() {
        // empty vector<int>: 10-byte header only.
        let mut w = WBuffer::new(0);
        w.write_stl_vec_i32(&[]).expect("write");
        assert_eq!(
            w.buffer().as_slice(),
            &[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]
        );

        // vector<int> [1, -2, 3]: count 18, n = 3, 12 raw BE bytes.
        let mut w = WBuffer::new(0);
        w.write_stl_vec_i32(&[1, -2, 3]).expect("write");
        let mut expected: Vec<u8> =
            vec![0x40, 0x00, 0x00, 0x12, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x03];
        expected.extend_from_slice(&1i32.to_be_bytes());
        expected.extend_from_slice(&(-2i32).to_be_bytes());
        expected.extend_from_slice(&3i32.to_be_bytes());
        assert_eq!(w.buffer().as_slice(), expected.as_slice());

        // vector<bool> [true, true]: one byte per element (01 01), count 8.
        let mut w = WBuffer::new(0);
        w.write_stl_vec_bool(&[true, true]).expect("write");
        assert_eq!(
            w.buffer().as_slice(),
            &[
                0x40, 0x00, 0x00, 0x08, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02, 0x01, 0x01
            ]
        );

        // vector<string> ["hi", ""]: bare WriteStdString blocks, no per-
        // element 00 0A.
        let mut w = WBuffer::new(0);
        w.write_stl_vec_string(&["hi".to_string(), String::new()])
            .expect("write");
        let expected: Vec<u8> = [
            &[0x40, 0x00, 0x00, 0x0A, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02][..],
            &[0x02, b'h', b'i'][..],
            &[0x00][..],
        ]
        .concat();
        assert_eq!(w.buffer().as_slice(), expected.as_slice());

        // A 300-byte string element uses the 0xFF + BE u32 length escape.
        let mut w = WBuffer::new(0);
        w.write_stl_vec_string(&["x".repeat(300)]).expect("write");
        let bytes = w.buffer();
        let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        // 2 + 4 + (5 + 300) = 311
        assert_eq!(count & !kByteCountMask as u32, 311);
        assert_eq!(&bytes[4..6], &[0x00, 0x0A]);
        assert_eq!(&bytes[8..10], &0x0001u16.to_be_bytes()); // n = 1
        assert_eq!(bytes[10], 0xFF);
        assert_eq!(&bytes[11..15], &300u32.to_be_bytes());
    }

    /// A `write_stl_vec_*` helper: writes one vector member into `w`.
    type WriteStlVecFn = fn(&mut WBuffer) -> Result<()>;

    /// The masked u32 count written by every `write_stl_vec_*` helper must
    /// cover exactly `version (2) + n (4) + body` for every element width
    /// and length class (empty, single, multi).
    #[test]
    fn write_stl_vec_count_covers_whole_block() {
        // (write closure, body length per element) pairs.
        let cases: Vec<(WriteStlVecFn, usize)> = vec![
            (|w| w.write_stl_vec_i8(&[]), 1),
            (|w| w.write_stl_vec_i8(&[1, 2, 3]), 1),
            (|w| w.write_stl_vec_u8(&[0, 255]), 1),
            (|w| w.write_stl_vec_i16(&[1, -2]), 2),
            (|w| w.write_stl_vec_u16(&[0, 65535]), 2),
            (|w| w.write_stl_vec_i32(&[1, -2, 3]), 4),
            (|w| w.write_stl_vec_u32(&[0, u32::MAX]), 4),
            (|w| w.write_stl_vec_i64(&[1, -2, 3]), 8),
            (|w| w.write_stl_vec_u64(&[0, u64::MAX]), 8),
            (|w| w.write_stl_vec_f32(&[1.5, -2.5]), 4),
            (|w| w.write_stl_vec_f64(&[1.5, -2.5, 3.5]), 8),
            (|w| w.write_stl_vec_bool(&[true, false]), 1),
            (
                |w| w.write_stl_vec_string(&["hi".to_string(), String::new()]),
                0,
            ),
        ];

        for (write, width) in cases {
            let mut w = WBuffer::new(0);
            write(&mut w).expect("write");
            let bytes = w.buffer();

            let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
            let cnt = (count & !kByteCountMask as u32) as usize;
            let version = u16::from_be_bytes([bytes[4], bytes[5]]);
            assert_eq!(version, 0x000A, "version must be 0x000A");
            // The body length is either n * width (fixed width) or the sum
            // of the string blocks (variable width): for the string case the
            // count check below uses the full consumed length instead.
            if width > 0 {
                let n = i32::from_be_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
                assert_eq!(cnt, 2 + 4 + n * width, "count mismatch");
                assert_eq!(bytes.len(), 10 + n * width, "layout mismatch");
            } else {
                assert_eq!(cnt, bytes.len() - 4, "count must cover the block");
            }
        }
    }

    /// A two-primitive test struct for the nested framing tests: the bare
    /// member sequence of `marshal` is `code i32` + `pt f32` (8 bytes).
    #[derive(Debug, PartialEq)]
    struct SimpleNested {
        code: i32,
        pt: f32,
    }

    impl Marshaler for SimpleNested {
        fn marshal(&self, w: &mut WBuffer) -> Result<i64> {
            let beg = w.pos();
            w.write_i32(self.code)?;
            w.write_f32(self.pt)?;
            Ok(w.pos() - beg)
        }
    }

    /// `write_struct_nested_array_member` must emit N CONSECUTIVE per-element
    /// `WriteClassBuffer` frames (`[masked u32 count][i16 version = 1][member
    /// sequence]`) with NO outer array frame and no extra wrapper — the
    /// layout decoded from the ROOT-written probe file for a
    /// `fixed[Inner; 2]` member.
    #[test]
    fn write_struct_nested_array_member_matches_probe_framing() {
        let elems = [
            SimpleNested { code: 7, pt: 1.5 },
            SimpleNested { code: -1, pt: 0.0 },
        ];
        let mut w = WBuffer::new(0);
        w.write_struct_nested_array_member(&elems).expect("write");
        let bytes = w.buffer();

        // Each element frame: count = version (2) + 4 + 4 = 10, version 1,
        // then the 8 bare member bytes.
        let mut expected: Vec<u8> = Vec::new();
        for e in &elems {
            expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0A]);
            expected.extend_from_slice(&[0x00, 0x01]);
            expected.extend_from_slice(&e.code.to_be_bytes());
            expected.extend_from_slice(&e.pt.to_be_bytes());
        }
        assert_eq!(bytes.len(), 2 * 14, "no outer array frame: 2 * 14 bytes");
        assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
    }

    /// `write_struct_vec_nested_member` must emit the object-wise
    /// `[masked u32 count][u16 version = 0x000A][i32 n][per-element
    /// WriteClassBuffer frames]` framing with the count covering
    /// `version (2) + n (4) + all element frames`, and the full 10-byte
    /// header for an empty vector.
    #[test]
    fn write_struct_vec_nested_member_matches_probe_framing() {
        // Empty vector: the full 10-byte header, nothing else.
        let mut w = WBuffer::new(0);
        w.write_struct_vec_nested_member(&Vec::<SimpleNested>::new())
            .expect("write");
        assert_eq!(
            w.buffer().as_slice(),
            &[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]
        );

        // Two elements: each frame is 14 bytes, count = 2 + 4 + 28 = 34.
        let elems = [
            SimpleNested { code: 7, pt: 1.5 },
            SimpleNested { code: -1, pt: 0.0 },
        ];
        let mut w = WBuffer::new(0);
        w.write_struct_vec_nested_member(&elems).expect("write");
        let bytes = w.buffer();

        let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        assert_eq!(count & kByteCountMask as u32, kByteCountMask as u32);
        assert_eq!((count & !kByteCountMask as u32) as usize, 34);
        assert_eq!(&bytes[4..6], &[0x00, 0x0A], "object-wise version");
        assert_eq!(&bytes[6..10], &2i32.to_be_bytes(), "n = 2");

        let mut expected: Vec<u8> =
            vec![0x40, 0x00, 0x00, 0x22, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02];
        for e in &elems {
            expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0A]);
            expected.extend_from_slice(&[0x00, 0x01]);
            expected.extend_from_slice(&e.code.to_be_bytes());
            expected.extend_from_slice(&e.pt.to_be_bytes());
        }
        assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
    }
}
