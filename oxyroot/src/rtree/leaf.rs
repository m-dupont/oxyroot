use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{
    Marshaler, MarshallerKind, RVersioner, Unmarshaler, ensure_maximum_supported_version,
};
use crate::root::traits::Named;
use crate::root::traits::Object;
use crate::rtree::branch::TBranch;
use crate::rtypes::FactoryItemRead;
use crate::{factory_all_for_register_impl, rbase};
use crate::{factory_fn_register_impl, rvers};
use log::trace;
use std::any::type_name;

#[derive(Debug, Clone)]
pub enum Leaf {
    Base(TLeaf),
    Element(LeafElement),
    I(LeafI),
    S(LeafS),
    D(LeafD),
    F(LeafF),
    B(LeafB),
    L(LeafL),
    O(LeafO),
    C(LeafC),
}

impl Marshaler for Leaf {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        match &self {
            // Leaf::Base(_) => {}
            Leaf::Element(i) => i.marshal(w),
            Leaf::I(i) => i.marshal(w),
            Leaf::S(i) => i.marshal(w),
            Leaf::L(i) => i.marshal(w),
            Leaf::B(i) => i.marshal(w),
            Leaf::D(i) => i.marshal(w),
            Leaf::F(i) => i.marshal(w),
            // Leaf::B(_) => {}
            // Leaf::L(_) => {}
            Leaf::O(i) => i.marshal(w),
            Leaf::C(i) => i.marshal(w),
            _ => Err(crate::rbytes::Error::Misc(format!(
                "not yet implemented: Leaf::marshal for {:?}",
                self
            ))),
        }
    }
}

impl Object for Leaf {
    fn class(&self) -> &'_ str {
        match &self {
            Leaf::Base(_) => "TLeaf",
            Leaf::Element(_) => "TLeafElement",
            Leaf::I(_) => "TLeafI",
            Leaf::S(_) => "TLeafS",
            Leaf::D(_) => "TLeafD",
            Leaf::F(_) => "TLeafF",
            Leaf::B(_) => "TLeafB",
            Leaf::L(_) => "TLeafL",
            Leaf::O(_) => "TLeafO",
            Leaf::C(_) => "TLeafC",
        }
    }
}

impl Named for Leaf {}

impl RVersioner for Leaf {
    fn rversion(&self) -> i16 {
        // Lot H5: delegate to each variant's own `RVersioner` implementation
        // (every TLeaf* subclass carries its own `rvers` constant) instead of
        // panicking with `todo!()`.
        match self {
            Leaf::Base(l) => l.rversion(),
            Leaf::Element(l) => l.rversion(),
            Leaf::I(l) => l.rversion(),
            Leaf::S(l) => l.rversion(),
            Leaf::D(l) => l.rversion(),
            Leaf::F(l) => l.rversion(),
            Leaf::B(l) => l.rversion(),
            Leaf::L(l) => l.rversion(),
            Leaf::O(l) => l.rversion(),
            Leaf::C(l) => l.rversion(),
        }
    }
}

impl Leaf {
    pub(crate) fn try_new<T: Marshaler>(
        b: &TBranch,
    ) -> core::result::Result<Self, crate::rdict::Error> {
        let tys = type_name::<T>();

        trace!(";Leaf.new.typename:{:?}", tys);

        let tleaf = TLeaf::default()
            .with_etype(std::mem::size_of::<T>() as i32)
            .with_name(b.named.name.clone())
            .with_title(b.named.name.clone())
            .with_len(1);

        fn make_leaf(tleaf: TLeaf, tys: &str) -> core::result::Result<Leaf, crate::rdict::Error> {
            let leaf = match tys {
                "i32" => Leaf::I(LeafI::new(tleaf)),
                "u32" => Leaf::I(LeafI::new(tleaf.with_unsigned(true))),
                "i16" => Leaf::S(LeafS::new(tleaf)),
                "u16" => Leaf::S(LeafS::new(tleaf.with_unsigned(true))),
                "i8" => Leaf::B(LeafB::new(tleaf)),
                "u8" => Leaf::B(LeafB::new(tleaf.with_unsigned(true))),
                "i64" => Leaf::L(LeafL::new(tleaf)),
                "u64" => Leaf::L(LeafL::new(tleaf.with_unsigned(true))),
                "f32" => Leaf::F(LeafF::new(tleaf)),
                "f64" => Leaf::D(LeafD::new(tleaf)),
                "bool" => Leaf::O(LeafO::new(tleaf)),
                "String" => Leaf::C(LeafC::new(tleaf)),
                _ => {
                    return Err(crate::rdict::Error::Unsupported(format!(
                        "unsupported leaf Rust type `{tys}`"
                    )));
                }
            };
            Ok(leaf)
        }

        let leaf = match T::kind() {
            MarshallerKind::Primitive => make_leaf(tleaf, tys)?,
            MarshallerKind::Array { shape, tys: t } => {
                let mut nelems: usize = 1;
                for s in &shape {
                    nelems = nelems.saturating_mul(*s as usize);
                }
                // Guard against a zero/empty shape (would divide by zero).
                if nelems == 0 {
                    return Err(crate::rdict::Error::Unsupported(format!(
                        "unsupported leaf Rust type `{tys}`: zero-element array shape"
                    )));
                }
                let etype = std::mem::size_of::<T>() as i32 / nelems as i32;
                trace!(";Leaf.new.nelems:{:?}", nelems);
                let tleaf = tleaf
                    .with_len(nelems as i32)
                    .with_etype(etype)
                    .with_title(format!("{}[{}]", b.named.name, nelems));
                make_leaf(tleaf, &t)?
            }
            MarshallerKind::Slice { .. } => {
                let tleaf = tleaf.with_etype(0);
                Leaf::Element(LeafElement::new(tleaf))
            }
            MarshallerKind::String => make_leaf(tleaf, "String")?,
            // A flat custom struct is written as ONE unsplit TBranchElement
            // entry whose payload is the bare raw member sequence, exactly as
            // ROOT's `TBranchElement::FillLeavesMember` writes it for a
            // non-split top-level branch (`0 <= fType <= 2`): that path runs
            // `ApplySequence(*fFillActionSequence, fObject)` with the
            // class's member-wise write actions
            // (`TStreamerInfo::GetWriteMemberWiseActions(kFALSE)`), i.e. one
            // raw member write per data member — NO per-entry count or class
            // version prefix (those only appear on the object-wise
            // `WriteClassBuffer`/`WriteObjectAny` path, which branch fills
            // never use). Verified against a ROOT 6.40.06-written basket:
            // entry offsets `68 101 134` (33-byte entries = raw members, no
            // framing). The `LeafElement` object is still used for the
            // on-file branch/leaf structure (`TLeafElement`, fLen = 1, as
            // written by ROOT for an unsplit struct branch), but the entry
            // payload is written without framing — see
            // `Leaf::write_to_buffer`.
            MarshallerKind::Struct { .. } => Leaf::Element(LeafElement::new(tleaf)),
        };

        trace!(";Leaf.new.leaf:{:?}", leaf);

        Ok(leaf)
    }

    pub(crate) fn tleaf(&self) -> &TLeaf {
        let l: &TLeaf = self.into();
        l
    }

    pub fn etype(&self) -> i32 {
        self.tleaf().etype
    }

    pub(crate) fn name(&self) -> &str {
        self.tleaf().named.name()
    }

    pub(crate) fn len(&self) -> i32 {
        self.tleaf().len
    }

    pub(crate) fn count_name(&self) -> Option<&str> {
        self.tleaf().count.as_ref().map(|c| c.name.as_str())
    }

    pub fn title(&self) -> &str {
        self.tleaf().title()
    }

    pub fn unsigned(&self) -> Option<bool> {
        match self {
            Leaf::Base(_) => None,
            Leaf::Element(_) => None,
            _ => Some(self.tleaf().unsigned),
        }
    }

    pub fn type_name(&self) -> Option<&str> {
        // Lot H5: read the `unsigned` flag directly from the inner `TLeaf`
        // (these arms never match `Leaf::Base` / `Leaf::Element`, for which
        // `unsigned()` returns `None`), instead of `.unwrap()`-ing the
        // `Option`.
        match self {
            Leaf::Base(_) => None,
            Leaf::Element(_) => None,

            Leaf::I(_) => Some(match self.tleaf().unsigned {
                true => "uint32_t",
                false => "int32_t",
            }),
            Leaf::S(_) => Some(match self.tleaf().unsigned {
                true => "uint16_t",
                false => "int16_t",
            }),
            Leaf::D(_) => Some("double"),
            Leaf::F(_) => Some("float"),
            Leaf::B(_) => Some(match self.tleaf().unsigned {
                true => "uint8_t",
                false => "int8_t",
            }),
            Leaf::L(_) => Some(match self.tleaf().unsigned {
                true => "uint64_t",
                false => "int64_t",
            }),
            Leaf::O(_) => Some("bool"),
            Leaf::C(_) => Some("char*"),
        }
    }

    pub(crate) fn write_to_buffer<T: Marshaler>(
        &mut self,
        w: &mut WBuffer,
        value: &T,
    ) -> crate::rbytes::Result<i64> {
        // The entry payload of a `Leaf::Element` branch: a flat custom struct
        // (`MarshallerKind::Struct`) writes its bare raw members (ROOT
        // `FillLeavesMember` member-wise sequence), everything else goes
        // through the framed `LeafElement` path.
        match self {
            Leaf::Base(_) => Err(crate::rbytes::Error::Misc(
                "not yet implemented: Leaf::write_to_buffer for TLeaf (Base)".to_string(),
            )),
            // A flat custom struct (`MarshallerKind::Struct`) is written per
            // entry as the bare raw member sequence, exactly as ROOT's
            // `TBranchElement::FillLeavesMember` does for a non-split
            // top-level branch: `ApplySequence` with the member-wise write
            // actions of the class streamer — one raw member write per data
            // member, with NO per-entry count or class version prefix (those
            // belong to the object-wise `WriteClassBuffer`/`WriteObjectAny`
            // path that branch fills never use). Verified against a ROOT
            // 6.40.06-written basket: entry offsets `68 101 134` (33-byte
            // raw members, no framing) and the basket buffer starts directly
            // with the raw members (`01 FFFFFFD6 3FC00000 ...`). The value
            // is a struct implementing `Marshaler` (typically
            // `#[derive(Marshaler)]`), whose `marshal` writes exactly those
            // raw members.
            Leaf::Element(l) => match T::kind() {
                MarshallerKind::Struct { .. } => {
                    let beg = w.pos();
                    value.marshal(w)?;
                    Ok(w.pos() - beg)
                }
                _ => l.write_to_buffer(w, value),
            },
            Leaf::I(_) => w.write_object(value),
            Leaf::S(_) => w.write_object(value),
            Leaf::D(_) => w.write_object(value),
            Leaf::F(_) => w.write_object(value),
            Leaf::B(_) => w.write_object(value),
            Leaf::L(_) => w.write_object(value),
            Leaf::O(_) => w.write_object(value),
            Leaf::C(l) => l.write_to_buffer(w, value),
        }
    }
}

impl<'a> From<&'a Leaf> for &'a TLeaf {
    fn from(l: &'a Leaf) -> Self {
        match l {
            Leaf::Base(ll) => ll,
            Leaf::Element(le) => &le.tleaf,
            Leaf::I(li) => &li.tleaf,
            Leaf::S(li) => &li.tleaf,
            Leaf::D(li) => &li.tleaf,
            Leaf::F(li) => &li.tleaf,
            Leaf::B(li) => &li.tleaf,
            Leaf::L(li) => &li.tleaf,
            Leaf::O(li) => &li.tleaf,
            Leaf::C(li) => &li.tleaf,
        }
    }
}

impl From<Leaf> for TLeaf {
    fn from(l: Leaf) -> Self {
        match l {
            Leaf::Base(ll) => ll,
            Leaf::Element(le) => le.tleaf,
            Leaf::I(li) => li.tleaf,
            Leaf::S(li) => li.tleaf,
            Leaf::D(li) => li.tleaf,
            Leaf::F(li) => li.tleaf,
            Leaf::B(li) => li.tleaf,
            Leaf::L(li) => li.tleaf,
            Leaf::O(li) => li.tleaf,
            Leaf::C(li) => li.tleaf,
        }
    }
}

/// Error returned when a factory object reports a `TLeaf*` class name but
/// cannot be downcast to the matching oxyroot leaf variant.
fn leaf_downcast_err(class: &str) -> String {
    format!("failed to downcast `{class}` factory object to its TLeaf variant")
}

impl TryFrom<Box<dyn FactoryItemRead>> for Leaf {
    type Error = crate::rbytes::Error;

    fn try_from(obj: Box<dyn FactoryItemRead>) -> crate::rbytes::Result<Self> {
        let cls = obj.class().to_string();
        match cls.as_str() {
            "TLeaf" => obj
                .downcast::<TLeaf>()
                .map(|o| Leaf::Base(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafI" => obj
                .downcast::<LeafI>()
                .map(|o| Leaf::I(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafS" => obj
                .downcast::<LeafS>()
                .map(|o| Leaf::S(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafF" => obj
                .downcast::<LeafF>()
                .map(|o| Leaf::F(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafD" => obj
                .downcast::<LeafD>()
                .map(|o| Leaf::D(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafB" => obj
                .downcast::<LeafB>()
                .map(|o| Leaf::B(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafL" => obj
                .downcast::<LeafL>()
                .map(|o| Leaf::L(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafO" => obj
                .downcast::<LeafO>()
                .map(|o| Leaf::O(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafC" => obj
                .downcast::<LeafC>()
                .map(|o| Leaf::C(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            "TLeafElement" => obj
                .downcast::<LeafElement>()
                .map(|o| Leaf::Element(*o))
                .map_err(|_| crate::rbytes::Error::Misc(leaf_downcast_err(&cls))),
            other => Err(crate::rbytes::Error::Misc(format!(
                "unsupported leaf class `{other}` (expected a TLeaf* class)"
            ))),
        }
    }
}
#[derive(Debug, Clone)]
struct LeafCount {
    name: String,
}

#[derive(Default, Debug, Clone)]
pub struct TLeaf {
    named: rbase::Named,
    shape: Vec<i32>,

    len: i32,
    // number of fixed length elements in the leaf's data.
    etype: i32,
    // number of bytes for this data type
    offset: i32,
    // offset in CLONES_ARRAY object
    hasrange: bool,
    // whether the leaf has a range
    unsigned: bool, // whether the leaf holds unsigned data (uint8, uint16, uint32 or uint64)
    // leaf count if variable length
    count: Option<LeafCount>,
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

pub fn leaf_dim(_s: &str) -> Option<Vec<i32>> {
    None
}

impl Unmarshaler for TLeaf {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, crate::rvers::Leaf, self.class())?;

        r.read_object(&mut self.named)?;

        self.shape = leaf_dim(self.title()).unwrap_or_default();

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
                            crate::rbytes::Error::Misc(
                                "not yet implemented: TLeaf.unmarshal pointer is not a TLeafElement"
                                    .to_string(),
                            )
                        })?,
                    "TLeafI" => p
                        .downcast::<LeafI>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Misc(
                                "TLeaf.unmarshal pointer is not a TLeafI".to_string(),
                            )
                        })?,
                    "TLeafS" => p
                        .downcast::<LeafS>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Misc(
                                "TLeaf.unmarshal pointer is not a TLeafS".to_string(),
                            )
                        })?,
                    "TLeafB" => p
                        .downcast::<LeafB>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Misc(
                                "TLeaf.unmarshal pointer is not a TLeafB".to_string(),
                            )
                        })?,
                    "TLeafL" => p
                        .downcast::<LeafL>()
                        .map(|l| l.tleaf.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Misc(
                                "TLeaf.unmarshal pointer is not a TLeafL".to_string(),
                            )
                        })?,
                    "TLeaf" => p
                        .downcast::<TLeaf>()
                        .map(|l| l.named.name().to_string())
                        .map_err(|_| {
                            crate::rbytes::Error::Misc(
                                "TLeaf.unmarshal pointer is not a TLeaf".to_string(),
                            )
                        })?,
                    other => {
                        return Err(crate::rbytes::Error::Misc(format!(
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
                return Err(crate::rbytes::Error::Misc(format!(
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

#[derive(Default, Debug, Clone)]
pub struct LeafC {
    rvers: i16,
    tleaf: TLeaf,
    min: i32,
    max: i32,
    // ptr: &i32;
}

impl LeafC {
    pub fn new(tleaf: TLeaf) -> Self {
        Self {
            tleaf,
            rvers: rvers::LEAF_C,
            ..Default::default()
        }
    }

    pub(crate) fn write_to_buffer(
        &mut self,
        w: &mut WBuffer,
        value: &impl Marshaler,
    ) -> crate::rbytes::Result<i64> {
        // TODO: implement LeafC::write_to_buffer from groot  ? needed ?
        let sz = w.write_object(value)?;
        if sz >= self.max as i64 {
            self.max = sz as i32;
        }
        if sz >= self.tleaf.len as i64 {
            self.tleaf.len = sz as i32;
        }
        trace!(";TLeafC.write_to_buffer.sz:{:?}", sz);
        Ok(sz)
    }
}

impl Unmarshaler for LeafC {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, crate::rvers::LEAF_C, self.class())?;

        self.rvers = hdr.vers;

        r.read_object(&mut self.tleaf)?;

        r.read_object(&mut self.min)?;
        r.read_object(&mut self.max)?;

        r.check_header(&hdr)?;

        Ok(())
    }
}

impl Marshaler for LeafC {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let _len = w.len().saturating_sub(1);
        trace!(";T{}.marshal.buf.pos:{:?}", "LeafC", w.pos());
        trace!(";T{}.marshal.min:{:?}", "LeafC", self.min);
        trace!(";T{}.marshal.max:{:?}", "LeafC", self.max);
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.tleaf)?;
        w.write_object(&self.min)?;
        w.write_object(&self.max)?;
        w.set_header(hdr)
    }
}

impl RVersioner for LeafC {
    fn rversion(&self) -> i16 {
        rvers::LEAF_C
    }
}

factory_all_for_register_impl!(LeafC, "TLeafC");

macro_rules! make_tleaf_variant {
    ($struct_name:ident, $root_name:literal, $field_type:ty) => {
        #[derive(Default, Debug, Clone)]
        pub struct $struct_name {
            rvers: i16,
            tleaf: TLeaf,
            min: $field_type,
            max: $field_type,
            // ptr: &i32;
        }

        impl $struct_name {
            pub fn new(tleaf: TLeaf) -> Self {
                // let tleaf = TLeaf::default()
                //     .with_etype(std::mem::size_of::<$field_type>() as i32)
                //     .with_name(name);
                Self {
                    tleaf,
                    rvers: rvers::$struct_name,
                    ..Default::default()
                }
            }
        }

        factory_all_for_register_impl!($struct_name, $root_name);

        impl RVersioner for $struct_name {
            fn rversion(&self) -> i16 {
                rvers::$struct_name
            }
        }

        // pub(crate) fn write_to_buffer(
        //     &mut self,
        //     w: &mut WBuffer,
        //     value: &impl Marshaler,
        // ) -> crate::rbytes::Result<i64> {
        //     let sz = w.write_object(value)?;
        //     if sz >= self.max as i64 {
        //         self.max = sz as i32;
        //     }
        //     if sz >= self.tleaf.len as i64 {
        //         self.tleaf.len = sz as i32;
        //     }
        //     trace!(";$struct_name.write_to_buffer.sz:{:?}", sz);
        //     Ok(sz)
        // }

        impl Unmarshaler for $struct_name {
            fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
                trace!(";{}.unmarshal.buf.pos:{:?}", $root_name, r.pos());
                let hdr = r.read_header(self.class())?;

                ensure_maximum_supported_version(hdr.vers, rvers::$struct_name, self.class())?;

                self.rvers = hdr.vers;

                r.read_object(&mut self.tleaf)?;

                r.read_object(&mut self.min)?;
                r.read_object(&mut self.max)?;

                r.check_header(&hdr)?;

                Ok(())
            }
        }

        impl Marshaler for $struct_name {
            fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
                let _len = w.len().saturating_sub(1);
                trace!(";{}.marshal.buf.pos:{:?}", $root_name, w.pos());
                trace!(";{}.marshal.min:{:?}", $root_name, self.min);
                trace!(";{}.marshal.max:{:?}", $root_name, self.max);
                let hdr = w.write_header(self.class(), Self::rversion(self))?;
                w.write_object(&self.tleaf)?;
                w.write_object(&self.min)?;
                w.write_object(&self.max)?;
                w.set_header(hdr)
            }
        }
    };
}

make_tleaf_variant!(LeafI, "TLeafI", i32);
make_tleaf_variant!(LeafB, "TLeafB", i8);
make_tleaf_variant!(LeafS, "TLeafS", i16);
make_tleaf_variant!(LeafL, "TLeafL", i64);
make_tleaf_variant!(LeafF, "TLeafF", f32);
make_tleaf_variant!(LeafD, "TLeafD", f64);
make_tleaf_variant!(LeafO, "TLeafO", bool);

/// LeafElement is a Leaf for a general object derived from OBJECT.
#[derive(Default, Debug, Clone)]
pub struct LeafElement {
    rvers: i16,
    tleaf: TLeaf,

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Lot H5: `Leaf::rversion` used to hit `todo!()`: it must delegate to
    /// each variant's `RVersioner` implementation without panicking.
    #[test]
    fn leaf_rversion_delegates_to_variants() {
        use crate::rbytes::RVersioner;

        assert_eq!(Leaf::Base(TLeaf::default()).rversion(), crate::rvers::Leaf);
        assert_eq!(
            Leaf::Element(LeafElement::new(TLeaf::default())).rversion(),
            crate::rvers::LeafElement
        );
        assert_eq!(
            Leaf::I(LeafI::new(TLeaf::default())).rversion(),
            crate::rvers::LeafI
        );
        assert_eq!(
            Leaf::S(LeafS::new(TLeaf::default())).rversion(),
            crate::rvers::LeafS
        );
        assert_eq!(
            Leaf::L(LeafL::new(TLeaf::default())).rversion(),
            crate::rvers::LeafL
        );
        assert_eq!(
            Leaf::B(LeafB::new(TLeaf::default())).rversion(),
            crate::rvers::LeafB
        );
        assert_eq!(
            Leaf::D(LeafD::new(TLeaf::default())).rversion(),
            crate::rvers::LeafD
        );
        assert_eq!(
            Leaf::F(LeafF::new(TLeaf::default())).rversion(),
            crate::rvers::LeafF
        );
        assert_eq!(
            Leaf::O(LeafO::new(TLeaf::default())).rversion(),
            crate::rvers::LeafO
        );
        assert_eq!(
            Leaf::C(LeafC::new(TLeaf::default())).rversion(),
            crate::rvers::LEAF_C
        );
    }

    /// Lot H5: `Leaf::type_name` used to `.unwrap()` the `Option<bool>` from
    /// `unsigned()`: it must work for signed and unsigned variants without
    /// panicking.
    #[test]
    fn leaf_type_name_signed_and_unsigned() {
        assert_eq!(
            Leaf::I(LeafI::new(TLeaf::default())).type_name(),
            Some("int32_t")
        );
        assert_eq!(
            Leaf::I(LeafI::new(TLeaf::default().with_unsigned(true))).type_name(),
            Some("uint32_t")
        );
        assert_eq!(
            Leaf::S(LeafS::new(TLeaf::default())).type_name(),
            Some("int16_t")
        );
        assert_eq!(
            Leaf::S(LeafS::new(TLeaf::default().with_unsigned(true))).type_name(),
            Some("uint16_t")
        );
        assert_eq!(
            Leaf::B(LeafB::new(TLeaf::default())).type_name(),
            Some("int8_t")
        );
        assert_eq!(
            Leaf::B(LeafB::new(TLeaf::default().with_unsigned(true))).type_name(),
            Some("uint8_t")
        );
        assert_eq!(
            Leaf::L(LeafL::new(TLeaf::default())).type_name(),
            Some("int64_t")
        );
        assert_eq!(
            Leaf::L(LeafL::new(TLeaf::default().with_unsigned(true))).type_name(),
            Some("uint64_t")
        );
        assert_eq!(
            Leaf::D(LeafD::new(TLeaf::default())).type_name(),
            Some("double")
        );
        assert_eq!(
            Leaf::F(LeafF::new(TLeaf::default())).type_name(),
            Some("float")
        );
        assert_eq!(
            Leaf::O(LeafO::new(TLeaf::default())).type_name(),
            Some("bool")
        );
        assert_eq!(
            Leaf::C(LeafC::new(TLeaf::default())).type_name(),
            Some("char*")
        );
        // Base / Element arms keep returning None (no panic).
        assert_eq!(Leaf::Base(TLeaf::default()).type_name(), None);
        assert_eq!(
            Leaf::Element(LeafElement::new(TLeaf::default())).type_name(),
            None
        );
    }

    /// Lot H5: `Leaf::try_new` used to hit `unimplemented!("ty = {}", tys)`
    /// via `make_leaf`: it must now return `Err(Error::Unsupported)` for an
    /// unsupported Rust type without panicking.
    #[test]
    fn leaf_try_new_supported_and_unsupported_types() {
        let b = TBranch::new("i".to_string());

        // Supported primitive: Ok with the expected leaf variant.
        let leaf = Leaf::try_new::<i32>(&b).expect("i32 leaf must build");
        assert!(matches!(leaf, Leaf::I(_)));
        let leaf = Leaf::try_new::<String>(&b).expect("String leaf must build");
        assert!(matches!(leaf, Leaf::C(_)));

        // Unsupported type name: Err(Unsupported), never a panic. (A manual
        // `Marshaler` whose `type_name` is not a known leaf Rust type
        // exercises the `make_leaf` fallback.)
        struct Weird;
        impl Marshaler for Weird {
            fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
                Ok(0)
            }
            fn kind() -> MarshallerKind
            where
                Self: Sized,
            {
                // Route through the `Primitive` arm so the test reaches the
                // `make_leaf` fallback for the unknown Rust type name.
                MarshallerKind::Primitive
            }
        }
        let err = Leaf::try_new::<Weird>(&b).unwrap_err();
        assert!(
            matches!(err, crate::rdict::Error::Unsupported(_)),
            "expected Error::Unsupported, got {err:?}"
        );
    }

    /// Truncated or malformed input to `TLeaf::unmarshal` must return `Err`,
    /// never panic.
    #[test]
    fn tleaf_unmarshal_truncated_returns_error() {
        // empty buffer: read_header fails with Err
        let mut r = RBuffer::new(&[], 0);
        let err = TLeaf::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // a few bytes only: the TNamed sub-object read must fail with Err
        let buf = [0_u8; 8];
        let mut r = RBuffer::new(&buf, 0);
        let err = TLeaf::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// `TLeaf::marshal` with a `count` set used to hit `todo!()`: it must now
    /// return `Err`.
    #[test]
    fn tleaf_marshal_with_count_returns_error() {
        let tleaf = TLeaf {
            count: Some(LeafCount {
                name: "n".to_string(),
            }),
            ..Default::default()
        };

        let mut w = WBuffer::new(0);
        let err = tleaf.marshal(&mut w).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
        assert!(err.to_string().contains("count"), "unexpected error: {err}");
    }

    /// `Leaf::marshal` for `Leaf::Base` used to hit `todo!()`: it must now
    /// return `Err`.
    #[test]
    fn leaf_marshal_base_returns_error() {
        let leaf = Leaf::Base(TLeaf::default());
        let mut w = WBuffer::new(0);
        let err = leaf.marshal(&mut w).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// `Leaf::write_to_buffer` for `Leaf::Base` used to hit `todo!()`: it must
    /// now return `Err`.
    #[test]
    fn leaf_write_to_buffer_base_returns_error() {
        let mut leaf = Leaf::Base(TLeaf::default());
        let value = 42i32;
        let mut w = WBuffer::new(0);
        let err = leaf.write_to_buffer(&mut w, &value).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }
}

#[cfg(test)]
mod try_from_tests {
    use super::Leaf;
    use crate::rtypes::FactoryItemRead;

    /// A `TNamed` factory object is not a `TLeaf*`: `Leaf::try_from` must
    /// return `Err(Error::Misc(_))` mentioning the actual class, never
    /// `todo!()`.
    #[test]
    fn leaf_try_from_wrong_class_returns_error() {
        let obj: Box<dyn FactoryItemRead> = Box::new(crate::rbase::Named::default());
        let err = Leaf::try_from(obj).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
        assert!(
            err.to_string().contains("TNamed"),
            "unexpected error message: {err}"
        );
    }
}
