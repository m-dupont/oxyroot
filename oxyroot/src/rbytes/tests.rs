use crate::rbytes::Marshaler;

/// ROOT 6.32.24 maps the branch leaftype tag `'O'` to a `TLeafO` leaf
/// (`tree/tree/src/TBranch.cxx:366`), so `bool` (`Bool_t`) must use the
/// `"O"` root code, not `"B"` (signed `Char_t` -> `TLeafB`).
#[test]
fn bool_root_code_is_o() {
    assert_eq!(<bool as Marshaler>::root_code(), "O");
}

/// `[T; N]` root codes are formatted `"[N]/{T}"`, so `[bool; N]` must
/// carry the bool `"O"` tag as well.
#[test]
fn bool_array_root_code_uses_o() {
    assert_eq!(<[bool; 3] as Marshaler>::root_code(), "[3]/O");
}
