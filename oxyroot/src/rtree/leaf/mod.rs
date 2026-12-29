mod base;
mod element;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod try_from_tests;
mod variants;

pub(crate) use base::TLeaf;
pub(crate) use element::LeafElement;
pub(crate) use variants::{LeafB, LeafC, LeafD, LeafF, LeafI, LeafL, LeafO, LeafS};

use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Marshaler, MarshallerKind, RVersioner};
use crate::root::traits::Named;
use crate::root::traits::Object;
use crate::rtree::branch::TBranch;
use crate::rtypes::FactoryItemRead;
use log::trace;
use regex::Regex;
use std::any::type_name;
use std::sync::LazyLock;

/// Parse the FIXED dimensions of a leaf title (e.g. `mat[2][3]`,
/// `arr[3]`, `x[n]`) in outer-to-inner order.
///
/// * Scalar (`x`) → `None` (no fixed dimensions).
/// * 1D fixed (`x[3]`) → `Some(vec![3])`.
/// * N-D fixed (`x[2][3]`, `x[2][3][4]`) → `Some(vec![2, 3])`,
///   `Some(vec![2, 3, 4])` — every consecutive numeric bracket group,
///   outer-to-inner, matching the C/ROOT declaration order.
/// * Variable-length (`x[n]`, bracket content references a counter leaf) →
///   `None` (existing behavior: the element count is resolved elsewhere).
/// * A mixed title with a non-numeric group after a numeric one
///   (`mat[2][n]`) → `None`: only a fully-numeric bracket sequence yields a
///   fixed shape, so a variable-length last dimension is never silently
///   parsed as fixed.
pub(crate) fn leaf_dim(s: &str) -> Option<Vec<i32>> {
    #[cfg_attr(
        not(test),
        expect(clippy::expect_used, reason = "compile-time constant regex literal")
    )]
    static RE_FIXED_DIM_GROUP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([1-9][0-9]*)\]").expect("valid static regex"));

    let groups: Vec<&str> = s.split('[').skip(1).collect();
    if groups.is_empty() {
        return None;
    }
    let mut dims = Vec::with_capacity(groups.len());
    for g in groups {
        let m = RE_FIXED_DIM_GROUP.captures(g)?;
        let d = m.get(1)?.as_str().parse::<i32>().ok()?;
        dims.push(d);
    }
    Some(dims)
}

#[derive(Debug, Clone)]
pub(crate) enum Leaf {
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
            _ => Err(crate::rbytes::Error::Format(format!(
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
            MarshallerKind::Unsupported => {
                return Err(crate::rdict::Error::Unsupported(format!(
                    "type `{tys}` does not implement Marshaler::kind() for TTree branch writing"
                )));
            }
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

    #[inline]
    pub(crate) fn is_direct_primitive_write(&self) -> bool {
        matches!(
            self,
            Leaf::I(_)
                | Leaf::S(_)
                | Leaf::D(_)
                | Leaf::F(_)
                | Leaf::B(_)
                | Leaf::L(_)
                | Leaf::O(_)
        )
    }

    // `#[inline]`: the leaf dispatch below is a match plus one inlinable
    // `WBuffer` write per primitive; inlining it into the monomorphized
    // `TypedMarshalerIter::marshal_batch` loop keeps the per-entry
    // bookkeeping (offsets, counters) in one place without the call
    // overhead.
    #[inline]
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
            Leaf::Base(_) => Err(crate::rbytes::Error::Format(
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
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafI" => obj
                .downcast::<LeafI>()
                .map(|o| Leaf::I(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafS" => obj
                .downcast::<LeafS>()
                .map(|o| Leaf::S(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafF" => obj
                .downcast::<LeafF>()
                .map(|o| Leaf::F(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafD" => obj
                .downcast::<LeafD>()
                .map(|o| Leaf::D(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafB" => obj
                .downcast::<LeafB>()
                .map(|o| Leaf::B(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafL" => obj
                .downcast::<LeafL>()
                .map(|o| Leaf::L(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafO" => obj
                .downcast::<LeafO>()
                .map(|o| Leaf::O(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafC" => obj
                .downcast::<LeafC>()
                .map(|o| Leaf::C(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            "TLeafElement" => obj
                .downcast::<LeafElement>()
                .map(|o| Leaf::Element(*o))
                .map_err(|_| crate::rbytes::Error::Format(leaf_downcast_err(&cls))),
            other => Err(crate::rbytes::Error::Format(format!(
                "unsupported leaf class `{other}` (expected a TLeaf* class)"
            ))),
        }
    }
}
