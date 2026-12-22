/// Pre-compiled regex for extracting the element type name from a
/// `vector<...>` template type name. Compiled once, reused across calls.
///
/// The element class allows spaces as well as letters, digits and `_`:
/// struct `Vec<T>` members write the canonical ROOT element spelling, which
/// for several primitives is a two-word type (`signed char`, `unsigned
/// char`, `unsigned short`, `unsigned int`, `unsigned long`).
use std::sync::OnceLock;

use regex::Regex;

pub(crate) fn vector_type_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    #[cfg_attr(
        not(test),
        expect(clippy::expect_used, reason = "compile-time constant regex literal")
    )]
    RE.get_or_init(|| Regex::new(r"vector<([A-Za-z_0123456789 ]+)>").expect("valid static regex"))
}
