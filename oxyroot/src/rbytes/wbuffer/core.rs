use crate::Marshaler;
use crate::rbytes::consts::{kByteCountMask, kClassMask, kMapOffset, kNewClassTag};
use crate::rbytes::error::Error;
use crate::rbytes::{Header, Result};
use crate::rtypes::factory::FactoryItemWrite;
use log::trace;

use super::{RefKey, WBuffer, encode_byte_count};

impl WBuffer {
    /// Patch the masked u32 byte count at `pos` so it covers every byte
    /// written between `pos + 4` and the current position (ROOT
    /// `SetByteCount` semantics), and return the number of bytes written.
    pub(crate) fn set_header_at(&mut self, pos: i64) -> Result<i64> {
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
            Error::Format(format!(
                "WBuffer.set_header: negative byte count {cnt}: {e}"
            ))
        })?;
        let cnt_u32 = encode_byte_count(cnt_usize)
            .map_err(|e| Error::Format(format!("WBuffer.set_header: byte count {cnt}: {e}")))?;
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

    /// Write the bare 4-byte reference word of an object already registered
    /// under `key` in this buffer's reference table (Lot 7c-2 back-references
    /// of a split `Vec<Inner>`: the `fBranchCount` of a `kSTLMemberNode`
    /// branch and the `fLeafCount` of a `kSTLMemberNode` leaf must point at
    /// the `kSTLNode` branch / its count leaf written EARLIER in the same
    /// buffer).
    ///
    /// The encoding is EXACTLY the `refs_p`-hit branch of
    /// [`WBuffer::write_class`](#method.write_class): the bare 32-bit offset
    /// word `refs_p[key]` (the registered `beg + kMapOffset`), which is the
    /// word ROOT's read path resolves through its object map
    /// (`TBufferFile::ReadObjectAny`, `io/io/src/TBufferFile.cxx`: a tag that
    /// is neither a byte-count placeholder nor a class tag is looked up in
    /// `fMap` and the already-read object is returned).
    ///
    /// Never writes nil and never silently skips: an unregistered key is a
    /// programming error (the referenced object must have been serialized
    /// first through [`WBuffer::write_object_any`] under the same key), so
    /// it returns `Err` instead of emitting a wrong word.
    pub(crate) fn write_object_ref(&mut self, key: RefKey) -> Result<()> {
        let ref64 = match self.refs_p.get(&key) {
            Some(ref64) => *ref64,
            None => {
                return Err(Error::Format(format!(
                    "WBuffer.write_object_ref: target key {key:?} is not registered in the \
                     reference table (the referenced object must be serialized first, through \
                     WBuffer::write_object_any under the same key)"
                )));
            }
        };
        // The exact encoding of the `refs_p`-hit branch of `write_class`:
        // the bare 32-bit offset word, no mask bit, no class tag.
        self.write_u32(ref64 as u32)
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.w.p.len()
    }

    /// Reserve capacity for at least `additional` more bytes, so a
    /// batched write loop ( [`MarshalerIter::marshal_batch`] ) never
    /// reallocates mid-basket. `Vec::reserve` semantics: the buffer is
    /// grown so it can hold `len() + additional` bytes without
    /// reallocating; the content is untouched.
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.w.p.reserve(additional);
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
            // Register the key BEFORE marshalling: a nested child (e.g. a
            // `kSTLMemberNode` branch's `fBranchCount` back-reference) may
            // reference this object through `write_object_ref` during its own
            // marshal, which requires the key to be present in `refs_p`
            // already. Mirrors the `kNewClassTag` branch below, which also
            // inserts before marshalling.
            self.refs_p.insert(addr, beg + kMapOffset);
            trace!(
                ";WBuffer.write_class.a{beg}.pos.before_marshall:{:?}",
                self.pos()
            );
            obj.marshal(self)?;
            trace!(
                ";WBuffer.write_class.a{beg}.pos.after_marshall:{:?}",
                self.pos()
            );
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

    #[inline]
    pub(crate) fn write_object(&mut self, obj: &impl Marshaler) -> Result<i64> {
        let beg = self.pos();
        let len = self.w.p.len();
        trace!(
            ";WBuffer.write_object.a{beg}.buf.value:{:?}",
            &self.p()[len..]
        );
        obj.marshal(self)
    }

    pub(crate) fn take_buf(&mut self) -> Vec<u8> {
        self.w.c = 0;
        std::mem::take(&mut self.w.p)
    }
}
