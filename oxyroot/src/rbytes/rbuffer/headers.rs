use crate::rbytes::Error;
use crate::rbytes::Header;
use crate::rbytes::Result;
use crate::rbytes::consts::{kByteCountMask, kClassMask, kMapOffset, kNewClassTag, kNullTag};
use crate::rbytes::rbuffer::RBufferRefsItem::{Func, SkippedClass};
use crate::rtypes;
use crate::rtypes::FactoryItemRead;
use log::trace;

use super::RBuffer;

impl<'a> RBuffer<'a> {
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
                return Err(Error::Format(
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
                self.refs
                    .get_or_insert_with(Default::default)
                    .insert(start + kMapOffset, ref_item);
                let end_pos = start + ((bcnt as i64) & !kByteCountMask);
                return self.skip_to_end_pos(end_pos);
            }
            return Err(Error::Format(format!(
                "rbytes: cannot skip class '{}' without byte count",
                cname
            )));
        }

        if vers > 0 {
            let end_pos = start + ((bcnt as i64) & !kByteCountMask);
            return self.skip_to_end_pos(end_pos);
        }

        Err(Error::Format(
            "rbytes: cannot skip object reference without byte count".to_string(),
        ))
    }
    fn skip_to_end_pos(&mut self, end_pos: i64) -> Result<()> {
        let cur = self.pos();
        let max_pos = self.offset as i64 + self.r.p.len() as i64;
        if end_pos < cur || end_pos > max_pos {
            return Err(Error::Format(format!(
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
                return Err(Error::Format(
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
                            .get_or_insert_with(Default::default)
                            .insert(start + kMapOffset, SkippedClass(cname.to_string()));
                        self.skip_to_end_pos(end)?;
                        return Ok(None);
                    }
                    return Err(e);
                }
            };

            if vers > 0 {
                trace!(
                    "fct start = {} kMapOffset = {}, start + kMapOffset = {}",
                    start,
                    kMapOffset,
                    start + kMapOffset
                );
                self.refs
                    .get_or_insert_with(Default::default)
                    .insert(start + kMapOffset, Func(*fct));
                // todo!()
            } else {
                return Err(Error::Format(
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
                return Err(Error::Format(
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

            let fct = match self.refs.as_ref().and_then(|m| m.get(&uref)) {
                Some(Func(fct)) => fct,
                Some(SkippedClass(cname)) => {
                    if skip_unknown && let Some(end) = end_pos {
                        self.skip_to_end_pos(end)?;
                        return Ok(None);
                    }
                    return Err(Error::Format(format!(
                        "rbytes: class '{}' is not registered in factory",
                        cname
                    )));
                }
                None => {
                    return Err(Error::Format(format!(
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
            return Err(Error::Format(format!(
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

        Err(Error::Format(format!(
            "RBuffer::skip_version: unsupported version {version} for class `{class}`"
        )))
    }
}
