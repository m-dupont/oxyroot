use crate::Marshaler;
use crate::rbytes::Result;
use crate::rbytes::error::Error;

use super::{WBuffer, encode_byte_count};

impl WBuffer {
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

    /// Write the `kSTLNode` element-count entry of a split `Vec<Inner>`
    /// column (Lot 7c-2), exactly as ROOT 6.40.06 writes the basket payload
    /// of a `kSTL` (`TStreamerSTL`) split parent branch: ONE bare 4-byte
    /// big-endian `i32` holding `vec.len()`, with NO `00 0A` version field
    /// and NO byte-count header.
    ///
    /// The count is the ONLY payload of the `kSTLNode` column: the element
    /// values themselves live in the sibling `kSTLMemberNode` child branches
    /// (one column per element field), which is what makes the split layout
    /// columnar. ROOT's read path (`TBranchElement::ReadLeaves` for a
    /// `kSTL` branch) reads exactly one `Int_t` per entry as the container
    /// size.
    ///
    /// Verified byte-exactly against the ROOT 6.40.06 probe: `n = 0` writes
    /// `00 00 00 00`, `n = 1` writes `00 00 00 01` and `n = 3` writes
    /// `00 00 00 03`.
    ///
    /// Returns `(element_count, bytes_written)`, so the split writer can
    /// update the column's `fMaximum` (`max_len = max(max_len, count)`) from
    /// the very same value it marshaled, without a second source of truth.
    ///
    /// # Errors
    ///
    /// Returns `Err` when `len` does not fit an `i32` (ROOT stores the
    /// container size as an `Int_t`), rather than silently truncating.
    pub fn write_stl_vec_len(&mut self, len: usize) -> Result<(usize, i64)> {
        let n = i32::try_from(len).map_err(|e| {
            Error::Format(format!(
                "WBuffer.write_stl_vec_len: element count {len} does not fit an i32 \
                 (ROOT kSTLNode column count): {e}"
            ))
        })?;
        let beg = self.pos();
        self.write_i32(n)?;
        Ok((len, self.pos() - beg))
    }

    /// Write the `String` column of a split `Vec<Inner>` (Lot 7c-2): the
    /// basket payload of a `kSTLMemberNode` child branch whose element field
    /// is a `std::string`, exactly as ROOT 6.40.06 writes it.
    ///
    /// The framing is
    ///
    /// ```text
    /// [masked u32 byte count][00 0A][TString_0][TString_1]...[TString_{n-1}]
    /// ```
    ///
    /// where
    ///
    /// * the masked u32 count covers everything AFTER the count field: the
    ///   two `00 0A` marker bytes plus every bare `TString` (ROOT
    ///   `TBufferFile::SetByteCount` semantics, shared with
    ///   [`WBuffer::write_stl_string_member`]),
    /// * `00 0A` is the two-byte `TStreamerSTLstring` marker prefix written
    ///   in front of every split `std::string` column,
    /// * each `TString` is a bare [`WBuffer::write_string`] (`u8` length, or
    ///   `0xFF` + `u32` length, then the raw UTF-8 bytes) with NO per-element
    ///   `00 0A` header — the marker appears ONCE for the whole column.
    ///
    /// Unlike a primitive `kSTLMemberNode` column (which writes ZERO bytes
    /// when the vector is empty), a `String` column ALWAYS writes the header,
    /// even when `n == 0`: the empty column is the 6 bytes
    /// `40 00 00 02 00 0a`. ROOT's read path unconditionally reads the
    /// `TStreamerSTLstring` header for the column, so skipping it on empty
    /// vectors would desynchronize every following entry.
    ///
    /// Verified byte-exactly against the ROOT 6.40.06 probe: `n = 0` gives
    /// `40 00 00 02 00 0a` (6 bytes), `[""]` gives `40 00 00 03 00 0a 00`
    /// (7 bytes), `["héllo"]` gives `40 00 00 09 00 0a 06 68 c3 a9 6c 6c 6f`
    /// (13 bytes), `["x", "yz"]` gives `40 00 00 07 00 0a 01 78 02 79 7a`
    /// (11 bytes).
    ///
    /// Returns the total number of bytes written for the entry.
    pub fn write_stl_member_strings<'a, I>(&mut self, iter: I) -> Result<i64>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let beg = self.pos();
        // Element blocks first, so the masked u32 count can cover the whole
        // column (marker included) before the header is written.
        let mut blocks: Vec<Vec<u8>> = Vec::new();
        for s in iter {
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
        // The byte count covers the marker `00 0A` plus every bare TString.
        let body: usize = blocks.iter().map(|b| b.len()).sum();
        let count = encode_byte_count(2 + body)?;
        self.write_u32(count)?;
        self.write_u8(0)?;
        self.write_u8(0x0A)?;
        for b in blocks {
            self.write_array_u8(&b)?;
        }
        Ok(self.pos() - beg)
    }
}
