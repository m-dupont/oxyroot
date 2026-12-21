use super::TLeaf;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Marshaler, RVersioner, Unmarshaler, ensure_maximum_supported_version};
use crate::root::traits::Object;
use crate::{factory_all_for_register_impl, rvers};
use log::trace;

/// LeafElement is a Leaf for a general object derived from OBJECT.
#[derive(Default, Debug, Clone)]
pub struct LeafElement {
    rvers: i16,
    pub(super) tleaf: TLeaf,

    /// element serial number in fInfo
    id: i32,
    /// leaf type
    pub(crate) ltype: i32,
    // ptr: &i32;
}

impl LeafElement {
    pub fn new(tleaf: TLeaf) -> Self {
        Self {
            tleaf,
            rvers: rvers::LeafElement,
            id: -1,
            ltype: -1,
        }
    }

    /// Set the ROOT `TLeafElement::fID` (`id` field, Lot 7a split writing).
    ///
    /// ROOT writes the field index for the leaf of a split sub-branch and
    /// `-2` for the leaf of a top-level split parent branch (verified
    /// empirically against the ROOT 6.40.06 probe).
    pub(crate) fn set_id(&mut self, id: i32) {
        self.id = id;
    }

    /// ROOT `TLeafElement::fID` (Lot 7a split writing).
    #[cfg(test)]
    pub(crate) fn id(&self) -> i32 {
        self.id
    }

    /// ROOT `TLeafElement::fType` (`ltype` field, Lot 7a split writing): the
    /// leaf type code. For a split child leaf it is the branch's
    /// `fStreamerType` streamer element type code (`tree/tree/src/
    /// TBranchElement.cxx`: `new TLeafElement(this, name, fID,
    /// fStreamerType)`); `-1` for a split parent placeholder leaf.
    #[cfg(test)]
    pub(crate) fn ltype(&self) -> i32 {
        self.ltype
    }

    /// Set the ROOT `TLeafElement::fLeafType` (`ltype` field, Lot 7a split
    /// writing).
    ///
    /// ROOT writes the leaf element-type code for the leaf of a split
    /// sub-branch and `-1` for the leaf of a top-level split parent branch
    /// (verified empirically against the ROOT 6.40.06 probe: `lentype = 0`
    /// for the parent leaf is the `TLeaf` element size, while `ltype = -1`
    /// for every leaf of the hierarchy).
    pub(crate) fn set_ltype(&mut self, ltype: i32) {
        self.ltype = ltype;
    }

    pub(crate) fn write_to_buffer(
        &mut self,
        w: &mut WBuffer,
        value: &impl Marshaler,
    ) -> crate::rbytes::Result<i64> {
        let _beg = w.pos();

        let hdr = w.write_header(self.class(), rvers::STREAMER_INFO)?;
        // w.write_array_u8(&a)?;
        w.write_object(value)?;
        w.set_header(hdr)
    }
}

impl Unmarshaler for LeafElement {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;
        trace!(";LeafElement.unmarshal.buf.pos:{:?}", r.pos());

        ensure_maximum_supported_version(hdr.vers, crate::rvers::LeafElement, self.class())?;

        self.rvers = hdr.vers;

        r.read_object(&mut self.tleaf)?;

        r.read_object(&mut self.id)?;
        r.read_object(&mut self.ltype)?;

        trace!(";LeafElement.unmarshal.self.id:{:?}", self.id);
        trace!(";LeafElement.unmarshal.self.ltype:{:?}", self.ltype);
        r.check_header(&hdr)?;

        Ok(())
    }
}

impl Marshaler for LeafElement {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let _len = w.len().saturating_sub(1);
        trace!(";LeafElement.marshal.buf.pos:{:?}", w.pos());
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.tleaf)?;
        w.write_i32(self.id)?;
        w.write_i32(self.ltype)?;
        w.set_header(hdr)
    }
}

impl RVersioner for LeafElement {
    fn rversion(&self) -> i16 {
        rvers::LeafElement
    }
}

factory_all_for_register_impl!(LeafElement, "TLeafElement");
