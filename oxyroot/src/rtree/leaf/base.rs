use super::{LeafB, LeafElement, LeafI, LeafL, LeafS};
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Marshaler, RVersioner, Unmarshaler, ensure_maximum_supported_version};
use crate::root::traits::{Named, Object};
use crate::{factory_fn_register_impl, rbase, rvers};
use log::trace;

#[derive(Debug, Clone)]
pub(super) struct LeafCount {
    pub(super) name: String,
}

#[derive(Default, Debug, Clone)]
pub struct TLeaf {
    pub(super) named: rbase::Named,
    pub(super) shape: Vec<i32>,

    pub(super) len: i32,
    // number of fixed length elements in the leaf's data.
    pub(super) etype: i32,
    // number of bytes for this data type
    pub(super) offset: i32,
    // offset in CLONES_ARRAY object
    pub(super) hasrange: bool,
    // whether the leaf has a range
    pub(super) unsigned: bool, // whether the leaf holds unsigned data (uint8, uint16, uint32 or uint64)
    // leaf count if variable length
    pub(super) count: Option<LeafCount>,
    // branch   BRANCH    // supporting branch of this leaf
}

impl TLeaf {
    pub(crate) fn with_name(mut self, name: String) -> Self {
        self.named.name = name;
        self
    }

    /// ROOT `TLeaf::fIsUnsigned` (Lot 7a split writing): whether the leaf
    /// holds unsigned data. The [`Leaf::unsigned`](crate::rtree::leaf::Leaf::unsigned)
    /// accessor returns `None` for `Leaf::Element` leaves (the on-file
    /// `TLeafElement` path), so the split writer's unit tests read the flag
    /// through this direct accessor.
    #[cfg(test)]
    pub(crate) fn is_unsigned(&self) -> bool {
        self.unsigned
    }

    pub(crate) fn with_title(mut self, title: String) -> Self {
        self.named.title = title;
        self
    }

    pub(crate) fn with_len(mut self, len: i32) -> Self {
        self.len = len;
        self
    }

    pub(crate) fn with_etype(mut self, etype: i32) -> Self {
        self.etype = etype;
        self
    }

    pub(crate) fn with_unsigned(mut self, unsigned: bool) -> Self {
        self.unsigned = unsigned;
        self
    }
}

impl Named for TLeaf {
    fn name(&self) -> &'_ str {
        self.named.name()
    }

    fn title(&self) -> &'_ str {
        self.named.title()
    }
}

impl Unmarshaler for TLeaf {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, crate::rvers::Leaf, self.class())?;

        r.read_object(&mut self.named)?;

        self.shape = super::leaf_dim(self.title()).unwrap_or_default();

        self.len = r.read_i32()?;
        self.etype = r.read_i32()?;
        self.offset = r.read_i32()?;
        self.hasrange = r.read_bool()?;
        self.unsigned = r.read_bool()?;

        let ptr = r.read_object_any_into()?;

        match ptr {
            None => {}
            Some(p) => {
                let count_name = match p.class() {
                    "TLeafElement" => p
                        .downcast::<LeafElement>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "not yet implemented: TLeaf.unmarshal pointer is not a TLeafElement"
                                    .to_string(),
                            )
                        })?,
                    "TLeafI" => p
                        .downcast::<LeafI>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "TLeaf.unmarshal pointer is not a TLeafI".to_string(),
                            )
                        })?,
                    "TLeafS" => p
                        .downcast::<LeafS>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "TLeaf.unmarshal pointer is not a TLeafS".to_string(),
                            )
                        })?,
                    "TLeafB" => p
                        .downcast::<LeafB>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "TLeaf.unmarshal pointer is not a TLeafB".to_string(),
                            )
                        })?,
                    "TLeafL" => p
                        .downcast::<LeafL>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "TLeaf.unmarshal pointer is not a TLeafL".to_string(),
                            )
                        })?,
                    "TLeaf" => p
                        .downcast::<TLeaf>()
                        .map(|l| l.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "TLeaf.unmarshal pointer is not a TLeaf".to_string(),
                            )
                        })?,
                    other => {
                        return Err(crate::rbytes::Error::Format(format!(
                            "can not read ptr:{other}"
                        )));
                    }
                };
                self.count = Some(LeafCount { name: count_name });
            }
        };

        if self.len == 0 {
            self.len = 1;
        }

        trace!(";TLeaf.unmarshal.buf.pos:{:?}", r.pos());
        trace!(";TLeaf.unmarshal.etype:{:?}", self.etype);
        trace!(";TLeaf.unmarshal.offset:{:?}", self.offset);
        trace!(";TLeaf.unmarshal.len:{:?}", self.len);
        trace!(";TLeaf.unmarshal.count:{:?}", self.count);
        trace!(";TLeaf.unmarshal.name:{:?}", self.named.name());
        trace!(";TLeaf.unmarshal.title:{:?}", self.named.title());
        trace!(";TLeaf.unmarshal.shape:{:?}", self.shape);
        // trace!(";TLeaf.marshal.buf.value:{:?}", &w.p()[len..]);

        r.check_header(&hdr)?;

        Ok(())
    }
}

impl Marshaler for TLeaf {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        trace!(";TLeaf.marshal.buf.pos:{:?}", w.pos());
        trace!(";TLeaf.marshal.etype:{:?}", self.etype);
        trace!(";TLeaf.marshal.offset:{:?}", self.offset);
        trace!(";TLeaf.marshal.len:{:?}", self.len);
        trace!(";TLeaf.marshal.count:{:?}", self.count);
        trace!(";TLeaf.marshal.name:{:?}", self.named.name());
        trace!(";TLeaf.marshal.title:{:?}", self.named.title());
        trace!(";TLeaf.marshal.buf.value:{:?}", &w.p()[len..]);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.named)?;
        w.write_i32(self.len)?;
        w.write_i32(self.etype)?;
        w.write_i32(self.offset)?;
        w.write_bool(self.hasrange)?;
        w.write_bool(self.unsigned)?;
        match &self.count {
            None => {
                w.write_object_nil()?;
            }
            Some(c) => {
                return Err(crate::rbytes::Error::Format(format!(
                    ";TLeaf.marshal.count:{:?}",
                    c
                )));
            }
        }
        trace!(";TLeaf.marshal.buf.value:{:?}", &w.p()[len..]);
        w.set_header(hdr)
    }
}

impl RVersioner for TLeaf {
    fn rversion(&self) -> i16 {
        rvers::Leaf
    }
}

factory_fn_register_impl!(TLeaf, "TLeaf");
