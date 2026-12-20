///
/// `btype` is set by ROOT when the branch is built (`TBranchElement.cxx`:
/// `-1` for a branch whose class has a custom streamer (`SetStreamerImp` /
/// class-level streamer, `TBranchElement.cxx:374`), `1` for a base-class
/// element, `2` for an object element, `3` for a `TClonesArray` element, `4`
/// for an STL container element) and by `TBranchElement::Build` for the
/// split sub-branches of a `TClonesArray` / STL element (`3` becomes `31`,
/// `4` becomes `41`, `TBranchElement.cxx:1160-1163` — the "member" flavours).
///
/// Non-standard values (e.g. the custom-streamer `-1`) are preserved in
/// [`BranchElementType::Other`] so inspection never panics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BranchElementType {
    /// `kLeafNode = 0` — plain leaf element (default).
    Leaf,
    /// `kBaseClassNode = 1` — base-class element of an inherited object.
    BaseClass,
    /// `kObjectNode = 2` — object element (sub-branches of an object member).
    Object,
    /// `kClonesNode = 3` — `TClonesArray` element.
    Clones,
    /// `kSTLNode = 4` — STL container element.
    Stl,
    /// `kClonesMemberNode = 31` — member (sub-)branch of a `TClonesArray` element.
    ClonesMember,
    /// `kSTLMemberNode = 41` — member (sub-)branch of an STL container element.
    StlMember,
    /// Any other `fType` value ROOT may write (e.g. `-1`, a branch whose
    /// class defines a custom streamer). Kept so inspection never panics.
    Other(i32),
}

impl BranchElementType {
    /// Map a raw `TBranchElement::fType` integer to its typed form, matching
    /// ROOT 6.32.24 `EBranchElementType` (`TBranchElement.h:238-249`).
    pub(crate) fn from_raw(raw: i32) -> Self {
        match raw {
            0 => Self::Leaf,
            1 => Self::BaseClass,
            2 => Self::Object,
            3 => Self::Clones,
            4 => Self::Stl,
            31 => Self::ClonesMember,
            41 => Self::StlMember,
            other => Self::Other(other),
        }
    }
}

impl std::fmt::Display for BranchElementType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Leaf => write!(f, "kLeafNode"),
            Self::BaseClass => write!(f, "kBaseClassNode"),
            Self::Object => write!(f, "kObjectNode"),
            Self::Clones => write!(f, "kClonesNode"),
            Self::Stl => write!(f, "kSTLNode"),
            Self::ClonesMember => write!(f, "kClonesMemberNode"),
            Self::StlMember => write!(f, "kSTLMemberNode"),
            Self::Other(raw) => write!(f, "unknown fType ({raw})"),
        }
    }
}
