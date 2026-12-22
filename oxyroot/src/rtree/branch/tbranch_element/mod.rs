mod marshal;
mod read;
mod streamer;
#[cfg(test)]
mod tests;

use crate::rbytes::wbuffer::RefKey;
use crate::rdict::Streamer;
use crate::rmeta::EReadWrite;
use crate::root::traits::Named;
use crate::rtree::branch::TBranch;
use crate::rtree::branch::tbranch_props::TBranchProps;
use crate::rtree::leaf::Leaf;
use crate::rtree::streamer_type::{_from_leaftype_to_str, clean_type_name};
use log::trace;
use regex::Regex;
use std::sync::LazyLock;

pub(crate) use streamer::BranchElementType;

#[derive(Default, Debug, Clone)]
pub struct TBranchElement {
    pub(crate) branch: TBranch,

    class_name: String,
    // class name of referenced object
    parent: String,
    // name of parent class
    clones: String,
    // named of class in TClonesArray (if any)
    chksum: i32,
    // checksum of class
    clsver: i16,
    // version number of class
    id: i32,
    // element serial number in fInfo
    btype: i32,
    // branch type
    /// branch streamer type
    stype: i32,

    max: i32,
    // maximum entries for a TClonesArray or variable array
    // bcount1: *tbranchElement // pointer to primary branchcount branch
    // bcount2: *tbranchElement // pointer to secondary branchcount branch
    /// Synthetic reference key this branch is serialized under when it must
    /// be back-referenced (Lot 7c-2 split `Vec<Inner>` writing): the
    /// `fBranchCount` slots of the `kSTLMemberNode` branches and the
    /// `fLeafCount` slot of the `kSTLNode`'s own leaf carry a bare 4-byte
    /// reference to the `kSTLNode` branch / its count leaf, which is itself
    /// serialized once — inline, first in the parent `fBranches` / `fLeaves`
    /// arrays — under this key.
    ///
    /// `RefKey::Id` (a synthetic atomic ID from `rdict::streamers::db::ID`),
    /// NEVER `RefKey::Ptr`: `attach_children` clones the children into the
    /// parent `fBranches` right before marshalling, so a raw heap address
    /// would not match the serialized clone. `None` for every branch that is
    /// not part of a split `Vec<Inner>` hierarchy.
    self_ref_key: Option<RefKey>,
    /// Reference key of the `kSTLNode` branch this `kSTLMemberNode` branch
    /// back-references through its persistent `fBranchCount` slot (Lot 7c-2
    /// split `Vec<Inner>` writing; ROOT `TBranchElement::SetBranchCount`,
    /// `tree/tree/src/TBranchElement.cxx`, reached from `BuildTitle` for a
    /// split `std::vector` member). `None` for every other branch: the slot
    /// is then written nil, exactly as before.
    branch_count_ref: Option<RefKey>,
    pub(crate) props: TBranchProps,
}
impl Named for TBranchElement {
    fn name(&self) -> &'_ str {
        self.branch.name()
    }
}
impl TBranchElement {
    pub fn new(class_name: String, tbranch: TBranch) -> Self {
        TBranchElement {
            class_name,
            branch: tbranch,
            stype: -1,
            id: -1,
            ..Default::default()
        }
    }

    pub fn streamer_type(&self) -> i32 {
        self.stype
    }

    /// Set the ROOT `TBranchElement::fCheckSum` / `fClassVersion` metadata of
    /// this branch (written as `chksum` / `clsver` in the marshalled
    /// `TBranchElement`), from the branch class's `TStreamerInfo`.
    ///
    /// ROOT writes the checksum and class version of the branch's class on
    /// the branch itself (`TBranchElement::SetObject` / `TBranchElement::
    /// Build`, `tree/tree/src/TBranchElement.cxx`); a branch carrying 0/0
    /// cannot be matched against its `TStreamerInfo` by ROOT when reading
    /// the file back (ROOT verifies `fCheckSum`/`fClassVersion` against the
    /// streamer info during `GetEntry`).
    pub(crate) fn set_class_metadata(&mut self, chksum: u32, clsver: i16) {
        self.chksum = chksum as i32;
        self.clsver = clsver;
    }

    /// Configure the `TBranchElement::fStreamerType` (`fID`) metadata of a
    /// split sub-branch (Lot 7a split writing).
    ///
    /// ROOT's `TBranchElement` sub-branch constructor (`tree/tree/src/
    /// TBranchElement.cxx`, the `TBranchElement(TClass*, TBranch*, Int_t
    /// fid)` overload) takes the streamer element index as `fid`: a
    /// non-negative `fid` sets `fStreamerType = sinfo->GetElement(fid)->
    /// GetType()` and `fID = fid`, while a negative `fid` (the top-level
    /// object sentinel, ROOT `TTree::Bronch` writes `-2` for the split
    /// parent branch) leaves `fStreamerType = -1` and sets `fID = -1`. The
    /// on-file `fID` / `fStreamerType` fields are distinct from the in-memory
    /// `self.id` / `self.stype` pair, so this setter carries both.
    pub(crate) fn set_split_streamer_meta(&mut self, fid: i32, streamer_type: i32) {
        self.id = fid;
        self.stype = streamer_type;
    }

    /// ROOT 6.32.24 / 6.40.06 `TBranchElement::fParentName`: the ROOT class
    /// name of the object this branch belongs to. ROOT writes the struct
    /// class name for split sub-branches (verified empirically: children of
    /// the `"evt"` / `"evt_dot."` split parents carry `GetParentName() ==
    /// "FlatEvt"`) and an empty string for the top-level split parent
    /// branch itself.
    pub(crate) fn set_parent_class_name(&mut self, parent: &str) {
        self.parent = parent.to_string();
    }

    /// Set the ROOT `TBranchElement::fClonesName` (`clones` field, Lot 7c-2
    /// split `Vec<Inner>` writing): the value-class name of a split STL
    /// container. ROOT writes the ELEMENT class name on a `kSTLNode`
    /// (`fType == 4`) counter branch (verified against the ROOT 6.40.06
    /// reference file: `hits` carries `clonesName = "HitR"`, the element
    /// struct) and an empty string elsewhere. ROOT's read path relies on it:
    /// `TBranchElement::GetCollectionProxy` builds the emulated-collection
    /// fallback name `vector<%s>` from `fClonesName`
    /// (root-6.40.06 `TBranchElement.cxx:2629`), so an empty name on a
    /// `kSTLNode` makes ROOT look up `vector<>`, fail to find a `TClass` and
    /// SIGSEGV dereferencing the null result.
    pub(crate) fn set_clones_name(&mut self, clones: &str) {
        self.clones = clones.to_string();
    }

    /// Set the ROOT `TBranchElement::fType` (`btype`) classification of this
    /// branch (Lot 7a split writing). ROOT writes `0` (`kLeafNode`) for both
    /// the split parent branch and its plain member sub-branches (verified
    /// empirically against the ROOT 6.40.06 probe: every `TBranchElement` of
    /// the `FlatEvt` split hierarchy has `fType = 0`).
    pub(crate) fn set_branch_element_type(&mut self, btype: i32) {
        self.btype = btype;
    }

    /// Set the ROOT `TBranchElement::fMaximum` (`max` field, Lot 7c-2 split
    /// `Vec<Inner>` writing): the maximum element count of a split
    /// `std::vector` column.
    ///
    /// ROOT bounds the container size its read path accepts by this field —
    /// `TBranchElement::ReadLeaves` raises `Error("Incorrect size read for
    /// the container ...")` and resets the size to 0 when
    /// `(n < 0) || (n > fMaximum)` (root-6.40.06 `TBranchElement.cxx:4353`,
    /// same in 6.32.24 at `:4031`) — so a column written with a maximum
    /// smaller than the largest vector actually stored is UNREADABLE. ROOT
    /// keeps it up to date while filling (`if (n > fMaximum) fMaximum = n`,
    /// `TBranchElement.cxx:1493`).
    ///
    /// `TLeafElement::GetMaximum()` simply delegates to the owning branch
    /// (`TLeafElement.h:57`: `return ((TBranchElement*)fBranch)->
    /// GetMaximum()`), and `TLeaf` itself has no serialized `fMaximum`
    /// (`TLeaf::GetMaximum()` is hardcoded `return 0`, `TLeaf.h:137`), so ONE
    /// write per branch is what makes both the branch and its leaf report the
    /// maximum to ROOT.
    pub(crate) fn set_maximum(&mut self, max: i32) {
        self.max = max;
    }

    /// ROOT `TBranchElement::fMaximum` (`max` field, Lot 7c-2 split writing).
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn maximum(&self) -> i32 {
        self.max
    }

    /// ROOT `TBranchElement::fType` (`btype` field, Lot 7c-2 split writing):
    /// the raw branch element type code (`0` `kLeafNode`, `2` `kObjectNode`,
    /// `4` `kSTLNode`, `41` `kSTLMemberNode`), read back by the split writer's
    /// unit tests.
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn btype(&self) -> i32 {
        self.btype
    }

    /// ROOT `TBranchElement::fID` (`id` field): the streamer element index of
    /// this branch. ROOT writes `-2` for a top-level split parent branch
    /// (`TTree::Bronch` sentinel) and the field index for split sub-branches.
    pub(crate) fn element_id(&self) -> i32 {
        self.id
    }

    /// Set the synthetic reference key this branch is serialized under when
    /// it must be back-referenced (Lot 7c-2 split `Vec<Inner>` writing); see
    /// the `self_ref_key` field documentation.
    pub(crate) fn set_self_ref_key(&mut self, key: RefKey) {
        self.self_ref_key = Some(key);
    }

    /// The synthetic reference key this branch is serialized under when it
    /// must be back-referenced (Lot 7c-2), `None` otherwise.
    pub(crate) fn self_ref_key(&self) -> Option<RefKey> {
        self.self_ref_key
    }

    /// Set the reference key of the `kSTLNode` branch this `kSTLMemberNode`
    /// branch back-references through its persistent `fBranchCount` slot
    /// (Lot 7c-2 split `Vec<Inner>` writing).
    pub(crate) fn set_branch_count_ref(&mut self, key: RefKey) {
        self.branch_count_ref = Some(key);
    }

    /// The reference key of the `kSTLNode` branch back-referenced through
    /// this branch's `fBranchCount` slot (Lot 7c-2), `None` otherwise.
    #[cfg(test)]
    pub(crate) fn branch_count_ref(&self) -> Option<RefKey> {
        self.branch_count_ref
    }

    /// ROOT `TBranchElement::fCheckSum` (Lot 7a split writing): the checksum
    /// of the class the branch belongs to, carried on the branch itself.
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn chksum(&self) -> i32 {
        self.chksum
    }

    /// ROOT `TBranchElement::fClassVersion` (Lot 7a split writing).
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn clsver(&self) -> i16 {
        self.clsver
    }

    /// ROOT `TBranchElement::fParentName` (Lot 7a split writing): the ROOT
    /// class name of the object this branch belongs to.
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn parent_name(&self) -> &str {
        &self.parent
    }

    /// ROOT 6.32.24 `TBranchElement::GetType()` (`TBranchElement.h`): the
    /// authoritative `EBranchElementType` of this branch, from the `btype`
    /// (`fType`) field. Non-standard values (e.g. `-1`, custom streamer) are
    /// reported as [`BranchElementType::Other`] instead of panicking.
    pub(crate) fn branch_element_type(&self) -> BranchElementType {
        BranchElementType::from_raw(self.btype)
    }

    pub fn class_name(&self) -> &str {
        &self.class_name
    }

    pub fn is_top_level(&self) -> Option<bool> {
        self.props.is_top_level
        // let props = self.props.take();
        // let ret = props.is_top_level;
        // self.props.set(props);
        // ret
    }

    pub fn set_is_top_level(&mut self, v: Option<bool>) {
        self.props.is_top_level = v;

        // let mut props = self.props.take();
        // props.is_top_level = v;
        // self.props.set(props);
    }

    pub(crate) fn streamer(&self) -> Option<&Streamer> {
        let sinfos = self.branch.sinfos.as_ref()?;
        let info = sinfos.get(self.class_name())?;

        // ROOT 6.32.24 indexes streamer elements positionally by their serial
        // number in the owning TStreamerInfo (TBranchElement.cxx guards every
        // lookup with `fID >= 0 && GetInfoImp() &&
        // GetInfoImp()->GetElement(fID)`, see TBranchElement.cxx:1055 and
        // TBranchElement.cxx:1795). When `fID` (parsed as `self.id`) is
        // valid, resolve the element by index first: this disambiguates
        // same-named members across classes / base classes, which a
        // name-based `find` cannot.
        if self.id >= 0 {
            if let Some(element) = info.element_by_id(self.id as usize) {
                return Some(element);
            }
            trace!(
                ";TBranchElement.streamer.{:?}: fID {} out of range for TStreamerInfo {:?}",
                self.name(),
                self.id,
                info.name()
            );
        }

        // No fID (ROOT uses -1 for a top-level object) or an out-of-range
        // fID: fall back to the legacy name-based lookup. This never panics
        // when the streamer info or the element is missing.
        info.get(self.clean_name())
    }

    pub fn item_type_name(&self) -> String {
        self._item_type_name()
    }

    fn _item_type_name(&self) -> String {
        // Lot H5: every unresolvable branch/leaf shape degrades to a safe
        // fallback string instead of `todo!()`/`panic!()`.
        let unknown = "unknown";
        if !self.branch.branches().is_empty() {
            if let Some(true) = self.is_top_level() {
                if !self.class_name.is_empty() {
                    return self.class_name.to_string();
                } else {
                    // A top-level branch with no class name: no type info.
                    return clean_type_name(self.class_name());
                }
            } else if let Some(streamer) = self.streamer() {
                return streamer.name().into();
                // trace!("current streamer = {:?}", streamer);
            }
            // No streamer resolved for a sub-branch: fall through to the
            // generic fallback below.
        } else if self.branch.leaves.len() == 1
            && let Some(leave) = self.branch.leaves.first()
        {
            trace!("leave = {:?}", leave);
            #[cfg_attr(
                not(test),
                expect(clippy::expect_used, reason = "compile-time constant regex literal")
            )]
            static RE_TITLE_HAS_DIMS: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"^([^\[\]]*)(\[[^\[\]]+\])+").expect("valid static regex")
            });
            #[cfg_attr(
                not(test),
                expect(clippy::expect_used, reason = "compile-time constant regex literal")
            )]
            static RE_ITEM_DIM_PATTERN: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"\[([1-9][0-9]*)\]").expect("valid static regex"));

            let m = RE_TITLE_HAS_DIMS.captures(leave.title());
            trace!("RE_TITLE_HAS_DIMS = {:?}", m);

            // Lot H5 / 2D fixed arrays: collect EVERY numeric bracket group
            // of the leaf title in outer-to-inner order (e.g. `mat[2][3]`
            // -> `[2, 3]`) instead of only the first one. A title with
            // brackets but no numeric group (variable-length `arr[n]`)
            // degrades to the "dimension 0" (`Some(vec![0])`) case, matching
            // the previous single-dimension behavior.
            let dims = if m.is_some() {
                let mut dims: Vec<i32> = RE_ITEM_DIM_PATTERN
                    .captures_iter(leave.title())
                    .filter_map(|c| c.get(1).and_then(|g| g.as_str().parse::<i32>().ok()))
                    .collect();
                if dims.is_empty() {
                    dims.push(0);
                }
                Some(dims)
            } else {
                None
            };

            return match leave.type_name() {
                Some(t) => t.into(),
                None => match leave {
                    Leaf::Base(_) => {
                        // A plain `TLeaf` carries no type information.
                        return clean_type_name(self.class_name());
                    }
                    Leaf::Element(leave) => {
                        let leaftype = leave.ltype;
                        if let Some(s) = _from_leaftype_to_str(leaftype) {
                            trace!("dims = {:?}", dims);
                            return match dims {
                                None => s.into(),
                                Some(dims) => {
                                    let mut ty = s.to_string();
                                    for d in &dims {
                                        if *d > 0 {
                                            ty.push_str(&format!("[{}]", d));
                                        } else {
                                            ty.push_str("[]");
                                        }
                                    }
                                    ty
                                }
                            };
                        }

                        if self.streamer_type() == EReadWrite::TString.to_i32() {
                            return "TString".to_string();
                        }

                        if self.streamer_type() == EReadWrite::Stl || self.streamer_type() == -1 {
                            match self.streamer() {
                                None => {
                                    return clean_type_name(self.class_name());
                                }
                                Some(s) => {
                                    return clean_type_name(s.item_type_name());
                                }
                            }
                        }

                        // Lot H5: no leaf-type / streamer information:
                        // fall back to the cleaned class name (or
                        // "unknown" when empty).
                        if !self.class_name().is_empty() {
                            return clean_type_name(self.class_name());
                        }
                        return unknown.to_string();
                    }
                    _ => {
                        // Lot H5: used to `panic!("Impossible to leaf like
                        // that")`; fall back to the class name.
                        if !self.class_name().is_empty() {
                            return clean_type_name(self.class_name());
                        }
                        return unknown.to_string();
                    }
                },
            };
        }

        self.branch.item_type_name()
    }

    fn clean_name(&self) -> &str {
        #[cfg_attr(
            not(test),
            expect(clippy::expect_used, reason = "compile-time constant regex literal")
        )]
        static RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(.*\.)*([^\.\[\]]*)(\[.*\])*").expect("valid static regex")
        });

        // Lot H5: an unmatched / groupless capture used to `.unwrap()`; fall
        // back to the raw name.
        RE.captures(self.name())
            .and_then(|c| c.get(2))
            .map_or(self.name(), |m| m.as_str())
    }
}
