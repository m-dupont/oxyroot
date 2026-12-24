use crate::error::VersionTooHighError;
use crate::rbytes::Error;
use crate::rbytes::{RVersioner, WBuffer, ensure_maximum_supported_version};
use crate::rdict::StreamerElement;
use crate::rmeta::{ESTLType, Enum, EnumNamed};
use crate::{
    Marshaler, Named, Object, RBuffer, Unmarshaler, factory_all_for_register_impl, rbytes, rmeta,
    rvers,
};
use log::trace;
use num_traits::ToPrimitive;

/// Parse a `[xmin,xmax,nbits]` range specifier from a `TStreamerElement`
/// title, mirroring ROOT's `TStreamerElement::GetRange`
/// (root-6.40.06 `core/meta/src/TStreamerElement.cxx`).
///
/// Returns `(xmin, xmax, factor)` as `(0.0, 0.0, 0.0)` whenever no valid
/// range specifier is present (empty title, bracketed units such as
/// `"energy [MeV]"`, malformed or reversed brackets, or a comma outside the
/// brackets). This function never panics. `pi` literals are not supported
/// (they parse as `0.0`); oxyroot does not use the `factor` field.
pub fn get_range(s: &str) -> (f64, f64, f64) {
    if s.is_empty() {
        return (0., 0., 0.);
    }

    // Locate a `[...]` block containing a comma. ROOT's `GetRange` looks at
    // the first `[`, then the first `]` after it; if that block holds no
    // comma it was probably a dimension specifier, so the search restarts at
    // the next bracket block.
    let Some(first) = s.find('[') else {
        return (0., 0., 0.);
    };
    let Some(close) = s[first + 1..].find(']').map(|i| first + 1 + i) else {
        return (0., 0., 0.);
    };
    let (beg, end) = match s[first + 1..close].find(',') {
        Some(_) => (first, close),
        None => {
            // First bracket has no comma: retry the next bracket block.
            let Some(second) = s[close + 1..].find('[').map(|i| close + 1 + i) else {
                return (0., 0., 0.);
            };
            let Some(close2) = s[second + 1..].find(']').map(|i| second + 1 + i) else {
                return (0., 0., 0.);
            };
            if s[second + 1..close2].find(',').is_none() {
                return (0., 0., 0.);
            }
            (second, close2)
        }
    };

    // Guard against reversed brackets (e.g. `"]invalid["`), where the
    // byte-index arithmetic below would otherwise be unsound.
    if beg + 1 >= end {
        return (0., 0., 0.);
    }

    let body = &s[beg + 1..end];

    // ROOT defaults `nbits` to 32 when not specified, and resets it to 32
    // when outside `[2, 32]` (`GetRange` above, which only logs an error).
    let Some((xmin_s, rest)) = body.split_once(',') else {
        return (0., 0., 0.);
    };
    let (xmax_s, nbits_s) = match rest.split_once(',') {
        Some((a, b)) => (a, b),
        None => (rest, "32"),
    };
    let nbits: i64 = match nbits_s.trim().parse::<i64>() {
        Ok(n) if (2..=32).contains(&n) => n,
        _ => 32,
    };

    let xmin = xmin_s.trim().parse::<f64>().unwrap_or(0.);
    let xmax = xmax_s.trim().parse::<f64>().unwrap_or(0.);

    // Mirrors `GetRange`'s tail: a conversion factor when `xmin < xmax`,
    // or the bit-truncation encoding (`xmin = nbits + 0.1`) when
    // `xmin >= xmax` with `nbits < 15`.
    if xmin < xmax {
        let bigint = if nbits < 32 {
            (1u64 << nbits) as f64
        } else {
            0xffff_ffff_u32 as f64
        };
        return (xmin, xmax, bigint / (xmax - xmin));
    }
    if nbits < 15 {
        return (nbits as f64 + 0.1, xmax, 0.);
    }
    (0., 0., 0.)
}

#[derive(Default, Debug, Clone)]
pub struct StreamerBase {
    pub(crate) element: StreamerElement,
    pub(crate) vbase: i32,
}

impl StreamerBase {
    pub fn vbase(&self) -> i32 {
        self.vbase
    }
}

impl Unmarshaler for StreamerBase {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        if hdr.vers > rvers::STREAMER_BASE {
            return Err(crate::rbytes::Error::VersionTooHigh(Box::new(
                VersionTooHighError {
                    class: self.class().into(),
                    version_read: hdr.vers,
                    max_expected: rvers::STREAMER_BASE,
                },
            )));
        }

        r.read_object(&mut self.element)?;

        if hdr.vers > 2 {
            self.vbase = r.read_i32()?;
        }

        r.check_header(&hdr)?;

        Ok(())
    }
}

impl RVersioner for StreamerBase {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_BASE
    }
}

impl Marshaler for StreamerBase {
    fn marshal(&self, w: &mut WBuffer) -> rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerBase.marshal.a{}.beg:{}", beg, beg);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerBase.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(";StreamerBase.marshal.a{beg}.buf.pos_element:{:?}", w.pos());
        w.write_object(&self.element)?;
        w.write_i32(self.vbase)?;
        trace!(";StreamerBase.marshal.a{beg}.buf.value:{:?}", &w.p()[len..]);
        trace!(
            ";StreamerBase.marshal.a{beg}.buf.len:{:?}",
            w.p()[len..].len()
        );

        w.set_header(hdr)
    }
}

#[derive(Default, Debug, Clone)]
pub(crate) struct StreamerString {
    pub(crate) element: StreamerElement,
}

impl StreamerString {
    pub fn element(&self) -> &StreamerElement {
        &self.element
    }
}

impl Unmarshaler for StreamerString {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_STRING, self.class())?;

        r.read_object(&mut self.element)?;
        r.check_header(&hdr)?;

        Ok(())
    }
}

impl Marshaler for StreamerString {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerString.marshal.a{}.beg:{}", beg, beg);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerString.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerString.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        w.write_object(&self.element)?;

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerString {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_STRING
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerBasicType {
    pub(crate) element: StreamerElement,
}

impl Unmarshaler for StreamerBasicType {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_BASIC_TYPE, self.class())?;

        r.read_object(&mut self.element)?;

        let mut etype = self.element.etype.to_i32();

        if EnumNamed::OffsetL.to_i32()? < etype && etype < EnumNamed::OffsetP.to_i32()? {
            etype -= EnumNamed::OffsetL.to_i32()?;
        }

        let mut basic = true;

        let etype = EnumNamed::from_i32(etype)?;

        match etype {
            EnumNamed::Bool | EnumNamed::UChar | EnumNamed::Char => {
                self.element.esize = 1;
            }
            EnumNamed::Short | EnumNamed::UShort => {
                self.element.esize = 2;
            }
            EnumNamed::Bits | EnumNamed::UInt | EnumNamed::Int | EnumNamed::Counter => {
                self.element.esize = 4;
            }
            EnumNamed::ULong | EnumNamed::ULong64 | EnumNamed::Long | EnumNamed::Long64 => {
                self.element.esize = 8;
            }
            EnumNamed::Float | EnumNamed::Float16 => {
                self.element.esize = 4;
            }
            EnumNamed::Double | EnumNamed::Double32 => {
                self.element.esize = 8;
            }
            EnumNamed::CharStar => {
                // unimplemented!()
                self.element.esize = 8;
                // self.element.esize =
            }

            _ => {
                basic = false;
            }
        }

        if basic && self.element.arr_len > 0 {
            self.element.esize *= self.element.arr_len;
        }

        // todo!();

        r.check_header(&hdr)?;

        Ok(())
    }
}

impl Marshaler for StreamerBasicType {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerBasicType.marshal.a{}.beg:{}", beg, beg);
        trace!(";StreamerBasicType.marshal.a{}.class:{}", beg, self.class());
        trace!(
            ";StreamerBasicType.marshal.a{}.vers:{}",
            beg,
            Self::rversion(self)
        );
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerBasicType.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerBasicType.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        w.write_object(&self.element)?;
        trace!(
            ";StreamerBasicType.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        trace!(
            ";StreamerBasicType.marshal.a{beg}.buf.len:{:?}",
            w.p()[len..].len()
        );

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerBasicType {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_BASIC_TYPE
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerObject {
    pub(crate) element: StreamerElement,
}

impl Unmarshaler for StreamerObject {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_OBJECT, self.class())?;

        r.read_object(&mut self.element)?;
        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for StreamerObject {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerObject.marshal.a{}.beg:{}", beg, beg);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerObject.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerObject.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        w.write_object(&self.element)?;

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerObject {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_OBJECT
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerObjectPointer {
    pub(crate) element: StreamerElement,
}

impl Unmarshaler for StreamerObjectPointer {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_OBJECT_POINTER, self.class())?;

        r.read_object(&mut self.element)?;
        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for StreamerObjectPointer {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerObjectPointer.marshal.a{}.beg:{}", beg, beg);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerObjectPointer.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerObjectPointer.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        w.write_object(&self.element)?;

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerObjectPointer {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_OBJECT_POINTER
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerObjectAny {
    pub(crate) element: StreamerElement,
}

impl Unmarshaler for StreamerObjectAny {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_OBJECT_ANY, self.class())?;

        r.read_object(&mut self.element)?;
        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for StreamerObjectAny {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerObjectAny.marshal.a{}.beg:{}", beg, beg);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerObjectAny.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerObjectAny.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        w.write_object(&self.element)?;

        trace!(
            ";StreamerObjectAny.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        trace!(
            ";StreamerObjectAny.marshal.a{beg}.buf.len:{:?}",
            w.p()[len..].len()
        );

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerObjectAny {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_OBJECT_ANY
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerObjectAnyPointer {
    pub(crate) element: StreamerElement,
}

impl Unmarshaler for StreamerObjectAnyPointer {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(
            hdr.vers,
            rvers::STREAMER_OBJECT_ANY_POINTER,
            self.class(),
        )?;

        r.read_object(&mut self.element)?;
        r.check_header(&hdr)?;
        Ok(())
    }
}

impl Marshaler for StreamerObjectAnyPointer {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.element)?;
        w.set_header(hdr)
    }
}

impl RVersioner for StreamerObjectAnyPointer {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_OBJECT_ANY_POINTER
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerBasicPointer {
    pub(crate) element: StreamerElement,
    /// version number of the class with the counter
    pub(crate) cvers: i32,
    /// name of data member holding the array count
    pub(crate) cname: String,
    /// name of the class with the counter
    pub(crate) ccls: String,
}

impl Marshaler for StreamerBasicPointer {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerBasicPointer.marshal.a{}.beg:{}", beg, beg);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerBasicPointer.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerBasicPointer.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        w.write_object(&self.element)?;
        w.write_i32(self.cvers)?;
        w.write_string(&self.cname)?;
        w.write_string(&self.ccls)?;
        trace!(
            ";StreamerBasicPointer.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        trace!(
            ";StreamerBasicPointer.marshal.a{beg}.buf.len:{:?}",
            w.p()[len..].len()
        );

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerBasicPointer {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_BASIC_POINTER
    }
}

impl Unmarshaler for StreamerBasicPointer {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_BASIC_POINTER, self.class())?;

        r.read_object(&mut self.element)?;

        self.cvers = r.read_i32()?;
        self.cname = r.read_string()?.to_string();
        self.ccls = r.read_string()?.to_string();

        r.check_header(&hdr)?;
        Ok(())
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerSTL {
    pub(crate) element: StreamerElement,
    /// type of STL vector
    pub(crate) vtype: rmeta::ESTLType,
    /// STL contained type
    pub(crate) ctype: rmeta::Enum,
}

impl StreamerSTL {
    /// The `TStreamerElement` carried by this `TStreamerSTL` (used by the
    /// streamer-info tests to assert the element metadata).
    #[cfg(test)]
    pub fn element(&self) -> &StreamerElement {
        &self.element
    }
}

impl Marshaler for StreamerSTL {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerSTL.marshal.a{}.beg:{}", beg, beg);
        trace!(";StreamerSTL.marshal.a{}.vtype:{:?}", beg, self.vtype);

        trace!(
            ";StreamerSTL.marshal.a{}.vtype_i32:{:?}",
            beg,
            self.vtype.to_i32()
        );
        trace!(";StreamerSTL.marshal.a{}.ctype:{:?}", beg, self.ctype);
        trace!(
            ";StreamerSTL.marshal.a{}.ctype_i32:{:?}",
            beg,
            self.ctype.to_i32()
        );
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerSTL.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(";StreamerSTL.marshal.a{beg}.buf.pos_element:{:?}", w.pos());
        w.write_object(&self.element)?;
        w.write_i32(self.vtype.to_i32().ok_or_else(|| {
            Error::Format(format!("cant convert vtype ({:?}) to i32 ", self.vtype))
        })?)?;
        w.write_i32(self.ctype.to_i32())?;
        trace!(";StreamerSTL.marshal.a{beg}.buf.value:{:?}", &w.p()[len..]);
        trace!(
            ";StreamerSTL.marshal.a{beg}.buf.len:{:?}",
            w.p()[len..].len()
        );

        w.set_header(hdr)
    }
}

impl RVersioner for StreamerSTL {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_STL
    }
}

impl Unmarshaler for StreamerSTL {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_STL, self.class())?;

        r.read_object(&mut self.element)?;

        self.vtype = rmeta::ESTLType::from_i32(r.read_i32()?)?;
        self.ctype = Enum::from_i32(r.read_i32()?);

        match self.vtype {
            ESTLType::STLmultimap | ESTLType::STLset => {
                if self.element.name().starts_with("std::set")
                    || self.element.name().starts_with("set")
                {
                    self.vtype = ESTLType::STLset;
                }

                if self.element.name().starts_with("std::multimap")
                    || self.element.name().starts_with("multimap")
                {
                    self.vtype = ESTLType::STLmultimap;
                }
            }
            _ => {}
        }

        r.check_header(&hdr)?;
        Ok(())
    }
}

#[derive(Default, Debug, Clone)]
pub struct StreamerSTLstring {
    pub(crate) streamer_stl: StreamerSTL,
}

impl RVersioner for StreamerSTLstring {
    /// On-file class version of a `TStreamerSTLstring` record is
    /// `rvers::STREAMER_STLSTRING` (2), the `TStreamerSTLstring`
    /// `ClassDef` version — not the wrapped `TStreamerSTL` version (3).
    /// Verified empirically against a ROOT 6.40.06-written `TStreamerInfo`
    /// record (probe1.root): the `label` element is written with header
    /// version 2, and the inner `TStreamerSTL` header carries version 3.
    fn rversion(&self) -> i16 {
        rvers::STREAMER_STLSTRING
    }
}

impl Marshaler for StreamerSTLstring {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerSTLstring.marshal.a{}.beg:{}", beg, beg);
        trace!(
            ";StreamerSTLstring.marshal.a{}.vtype:{:?}",
            beg, self.streamer_stl.vtype
        );

        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerSTLstring.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerSTLstring.marshal.a{beg}.buf.pos_element:{:?}",
            w.pos()
        );
        // The wrapped `TStreamerSTL` writes its own header (version
        // `STREAMER_STL` = 3), its element and its `fSTLtype`/`fCtype`
        // trailing i32s, exactly as a `TStreamerSTL` record does.
        w.write_object(&self.streamer_stl)?;

        w.set_header(hdr)
    }
}

impl Unmarshaler for StreamerSTLstring {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::STREAMER_STLSTRING, self.class())?;

        r.read_object(&mut self.streamer_stl)?;
        r.check_header(&hdr)?;
        Ok(())
    }
}

factory_all_for_register_impl!(StreamerBase, "TStreamerBase");
factory_all_for_register_impl!(StreamerString, "TStreamerString");
factory_all_for_register_impl!(StreamerBasicType, "TStreamerBasicType");
factory_all_for_register_impl!(StreamerObject, "TStreamerObject");
factory_all_for_register_impl!(StreamerObjectPointer, "TStreamerObjectPointer");
factory_all_for_register_impl!(StreamerObjectAny, "TStreamerObjectAny");
factory_all_for_register_impl!(StreamerObjectAnyPointer, "TStreamerObjectAnyPointer");
factory_all_for_register_impl!(StreamerBasicPointer, "TStreamerBasicPointer");
factory_all_for_register_impl!(StreamerSTL, "TStreamerSTL");
factory_all_for_register_impl!(StreamerSTLstring, "TStreamerSTLstring");

#[cfg(test)]
mod tests {
    use super::get_range;
    use crate::Unmarshaler;

    /// No valid `[xmin,xmax,nbits]` range specifier: every input below must
    /// return `(0.0, 0.0, 0.0)` and never panic.
    #[test]
    fn get_range_without_valid_range_returns_zeros() {
        // Empty title.
        assert_eq!(get_range(""), (0.0, 0.0, 0.0));
        // No brackets at all.
        assert_eq!(get_range("energy"), (0.0, 0.0, 0.0));
        // Bracketed units: a valid-looking bracket block without a comma is
        // ignored (ROOT GetRange).
        assert_eq!(get_range("energy [MeV]"), (0.0, 0.0, 0.0));
        assert_eq!(get_range("pt [GeV/c]"), (0.0, 0.0, 0.0));
        // Bracket block without comma, then a second comma outside brackets.
        assert_eq!(get_range("x [cm], calibrated"), (0.0, 0.0, 0.0));
        // Reversed / malformed brackets (would have broken the slicing).
        assert_eq!(get_range("]invalid["), (0.0, 0.0, 0.0));
        assert_eq!(get_range("]["), (0.0, 0.0, 0.0));
        // Bracket without closing bracket.
        assert_eq!(get_range("[0,10"), (0.0, 0.0, 0.0));
        // Unparseable bounds fall back to 0.0 for each field.
        assert_eq!(get_range("[a,b,c]"), (0.0, 0.0, 0.0));
    }

    /// Valid `[xmin,xmax(,nbits)]` range specifiers parse per ROOT's
    /// `GetRange` (root-6.40.06 `core/meta/src/TStreamerElement.cxx`):
    /// `factor = bigint/(xmax-xmin)` with `bigint = 1 << nbits` (default 32),
    /// or the `nbits + 0.1` bit-truncation encoding when `xmin >= xmax` and
    /// `nbits < 15`.
    #[test]
    fn get_range_valid_specifiers_parse() {
        // [0,10] with the default nbits = 32: factor = 0xffffffff / 10.
        let (xmin, xmax, factor) = get_range("[0,10]");
        assert_eq!(xmin, 0.0);
        assert_eq!(xmax, 10.0);
        assert!((factor - (0xffffffffu64 as f64) / 10.0).abs() < 1e-6);

        // [0,10,8]: factor = 2^8 / 10.
        let (xmin, xmax, factor) = get_range("[0,10,8]");
        assert_eq!(xmin, 0.0);
        assert_eq!(xmax, 10.0);
        assert!((factor - 256.0 / 10.0).abs() < 1e-9);

        // Units after the closing bracket do not hide the range.
        let (xmin, xmax, factor) = get_range("energy [0,10] MeV");
        assert_eq!(xmin, 0.0);
        assert_eq!(xmax, 10.0);
        assert!((factor - (0xffffffffu64 as f64) / 10.0).abs() < 1e-6);

        // Dimension-specifier fallback: the first bracket has no comma.
        let (xmin, xmax, _) = get_range("x[10][0,10]");
        assert_eq!(xmin, 0.0);
        assert_eq!(xmax, 10.0);

        // nbits out of [2, 32] is reset to 32 (ROOT GetRange).
        let (_, _, factor) = get_range("[0,10,64]");
        assert!((factor - (0xffffffffu64 as f64) / 10.0).abs() < 1e-6);

        // Inverted range with nbits < 15: xmin becomes nbits + 0.1.
        let (xmin, xmax, factor) = get_range("[10,0,8]");
        assert_eq!(xmin, 8.1);
        assert_eq!(xmax, 0.0);
        assert_eq!(factor, 0.0);
    }

    /// `StreamerSTL::unmarshal` must return an `Err` (mapped from
    /// `CantMakeError::ESTLTypeFromInteger`) instead of panicking on
    /// `.unwrap()` when the on-file `fSTLtype` is not a valid `ESTLType`.
    #[test]
    fn streamer_stl_invalid_vtype_returns_error() {
        use crate::rbytes::Error;
        use crate::rdict::streamers::streamer_types::StreamerSTL;

        let mut bytes = Vec::new();
        // TStreamerSTL header: masked byte count + version 3. The mask bit
        // (0x40000000) is required so read_header reads the version from the
        // second u16; TStreamerSTL::unmarshal does NOT call check_header, so
        // the count value is not verified.
        bytes.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        bytes.extend_from_slice(&3i16.to_be_bytes());
        // TStreamerElement header: masked byte count + version 4.
        bytes.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        bytes.extend_from_slice(&4i16.to_be_bytes());
        // TStreamerElement::named (TNamed): its own header (masked count +
        // version 1) + Object + name + title.
        bytes.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        bytes.extend_from_slice(&1i16.to_be_bytes());
        // rbase::Object: version (skip_version reads the i16 = 1) + id + bits.
        // bits = 0x3000000 keeps K_IS_REFERENCED clear (no extra u16).
        bytes.extend_from_slice(&1i16.to_be_bytes());
        bytes.extend_from_slice(&0u32.to_be_bytes()); // id
        bytes.extend_from_slice(&0x300_0000u32.to_be_bytes()); // bits
        bytes.push(0); // name string: empty
        bytes.push(0); // title string: empty
        // fType (i32), fSize (i32), fArrayLength (i32), fArrayDim (i32)
        bytes.extend_from_slice(&300i32.to_be_bytes()); // kSTL
        bytes.extend_from_slice(&24i32.to_be_bytes());
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.extend_from_slice(&0i32.to_be_bytes());
        // fMaxIndex [i32; 5]
        for _ in 0..5 {
            bytes.extend_from_slice(&0i32.to_be_bytes());
        }
        // fTypeName (u8 length-prefixed string)
        bytes.push(0);
        // invalid fSTLtype: 9999 is not a valid ESTLType. ESTLType::from_i32
        // errors BEFORE check_header, so the streamer byte count need not be
        // exact.
        bytes.extend_from_slice(&9999i32.to_be_bytes());
        // fCtype
        bytes.extend_from_slice(&61i32.to_be_bytes());

        let mut r = crate::RBuffer::new(&bytes, 0);
        let mut stl = StreamerSTL::default();
        let err = stl.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }
}
