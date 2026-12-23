//! Binary serialization for [`TBranchElement`]: the [`Unmarshaler`] and
//! [`Marshaler`] implementations (ROOT `TBranchElement::Streamer` read/write),
//! the [`RVersioner`] version binding and the factory registration.

use super::TBranchElement;
use super::streamer::BranchElementType;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{RVersioner, ensure_maximum_supported_version};
use crate::root::traits::{Named, Object};
use crate::{Marshaler, RBuffer, Unmarshaler, factory_fn_register_impl};
use log::trace;

impl Unmarshaler for TBranchElement {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let beg = r.pos();
        trace!(";TBranchElement.unmarshal.{beg}.call:{:?}", true);
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, crate::rvers::BRANCH_ELEMENT, self.class())?;

        trace!(
            ";TBranchElement.unmarshal.{beg}.pos.before.branch:{:?}",
            r.pos()
        );
        r.read_object(&mut self.branch)?;

        if self.branch.write_basket as usize >= self.branch.max_baskets as usize {
            return Err(crate::rbytes::Error::Format(format!(
                ";TBranchElement.unmarshal.{beg}: write_basket ({}) >= max_baskets ({})",
                self.branch.write_basket, self.branch.max_baskets
            )));
        }

        self.class_name = r.read_string()?.to_string();
        trace!(";TBranchElement.unmarshal.class_name:{:?}", self.class_name);

        // trace!("class = {}", self.class);

        if hdr.vers > 1 {
            self.parent = r.read_string()?.to_string();
            self.clones = r.read_string()?.to_string();
            self.chksum = r.read_i32()?;
        }
        if hdr.vers >= 10 {
            self.clsver = r.read_i16()?;
        } else {
            self.clsver = r.read_u32()? as i16;
        }

        trace!(";TBranchElement.unmarshal.hdr.vers:{:?}", hdr.vers);

        self.id = r.read_i32()?;
        self.btype = r.read_i32()?;
        self.stype = r.read_i32()?;

        trace!(";TBranchElement.unmarshal.id:{:?}", self.id);
        trace!(";TBranchElement.unmarshal.btype:{:?}", self.btype);
        trace!(";TBranchElement.unmarshal.stype:{:?}", self.stype);

        // Consult the authoritative ROOT 6.32.24 `EBranchElementType`
        // (TBranchElement.h:238-249) right after `btype` is parsed: the typed
        // form is what the rest of the crate relies on instead of ad-hoc
        // inference. Unimplemented flavours (Clones/ClonesMember, i.e. object
        // clones) and unknown/legacy `fType` values (e.g. the custom-streamer
        // `-1`, TBranchElement.cxx:374) are reported explicitly instead of
        // tripping a `todo!()`/panic.
        match self.branch_element_type() {
            BranchElementType::Leaf
            | BranchElementType::BaseClass
            | BranchElementType::Object
            | BranchElementType::Stl
            | BranchElementType::StlMember => {}
            BranchElementType::Clones | BranchElementType::ClonesMember => trace!(
                ";TBranchElement.unmarshal.{beg}: TClonesArray branch element ({}): reading object clones is not supported yet",
                self.branch_element_type()
            ),
            BranchElementType::Other(raw) => trace!(
                ";TBranchElement.unmarshal.{beg}: non-standard fType ({raw}) on branch {:?}",
                self.name()
            ),
        }

        if hdr.vers > 1 {
            self.max = r.read_i32()?;

            let _bcount1 = r.read_object_any_into()?;
            if _bcount1.is_some() {
                return Err(crate::rbytes::Error::Format(format!(
                    ";TBranchElement.unmarshal.{beg}: unexpected non-null fBranchCount object"
                )));
            }
            let _bcount2 = r.read_object_any_into()?;
            if _bcount2.is_some() {
                return Err(crate::rbytes::Error::Format(format!(
                    ";TBranchElement.unmarshal.{beg}: unexpected non-null fBranchCount2 object"
                )));
            }

            // bcount1 := r.ReadObjectAny()
            // if bcount1 != nil {
            //     b.bcount1 = bcount1.(*tbranchElement)
            // }

            // bcount2 := r.ReadObjectAny()
            // if bcount2 != nil {
            //     b.bcount2 = bcount2.(*tbranchElement)
            // }
        }

        Ok(())
    }
}

impl Marshaler for TBranchElement {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let beg = w.pos();
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";TBranchElement.marshal.{beg}.pos.before.branch:{:?}",
            w.pos()
        );
        w.write_object(&self.branch)?;
        w.write_string(&self.class_name)?;
        trace!(";TBranchElement.marshal.{beg}.class:{:?}", self.class());
        trace!(";TBranchElement.marshal.class_name:{:?}", self.class_name);
        trace!(";TBranchElement.marshal.chksum:{:?}", self.chksum);
        trace!(";TBranchElement.marshal.id:{:?}", self.id);
        trace!(";TBranchElement.marshal.btype:{:?}", self.btype);
        trace!(";TBranchElement.marshal.stype:{:?}", self.stype);
        w.write_string(&self.parent)?;
        w.write_string(&self.clones)?;
        w.write_i32(self.chksum)?;
        w.write_u16(self.clsver as u16)?;
        w.write_i32(self.id)?;
        w.write_i32(self.btype)?;
        w.write_i32(self.stype)?;
        w.write_i32(self.max)?;
        // w.write_object_any(&obj)?;
        // w.write_object_any(&obj)?;
        // The two `fBranchCount` slots are ROOT persistent back-references
        // (`TBranchElement.h:83-84`, `ClassDefOverride(TBranchElement, 10)`):
        // `TBranchElement::Streamer` streams them through `WriteClassBuffer`
        // (TStreamerInfo-driven), and ROOT reconstructs them ONLY on the write
        // side (`BuildTitle` -> `SetBranchCount`, TBranchElement.cxx:1222) —
        // NEVER on the read path. `GetCollectionProxy` dereferences
        // `fBranchCount` without a null check for `fType == 41`
        // (TBranchElement.cxx:2645-2647), so a nil slot on a split
        // `kSTLMemberNode` column SIGSEGVs ROOT's reader.
        //
        // Lot 7c-2 split `Vec<Inner>` writing: a `kSTLMemberNode` branch
        // (`branch_count_ref = Some`) emits the bare 4-byte reference word of
        // the `kSTLNode` branch — serialized earlier, in the same buffer, in
        // the parent `fBranches` array — instead of nil; ROOT resolves the
        // word through its object map (`TBufferFile::ReadObjectAny`) and
        // rebuilds `fBranchCount` from the already-read `kSTLNode`. The second
        // slot (`fBranchCount2`) stays nil, matching ROOT (never set for a
        // split `std::vector`).
        if let Some(key) = self.branch_count_ref {
            w.write_object_ref(key)?;
        } else {
            w.write_object_nil()?;
        }
        w.write_object_nil()?;
        w.set_header(hdr)?;
        Ok(w.pos() - beg)
    }
}

impl RVersioner for TBranchElement {
    fn rversion(&self) -> i16 {
        crate::rvers::BRANCH_ELEMENT
    }
}

factory_fn_register_impl!(TBranchElement, "TBranchElement");
