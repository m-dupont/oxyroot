use crate::rdict::Streamer;
use crate::rmeta::{EReadWrite, Enum, EnumNamed};
use log::trace;
use regex::Regex;
use std::sync::LazyLock;

#[cfg_attr(
    not(test),
    expect(clippy::expect_used, reason = "compile-time constant regex literal")
)]
static RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\b([A-Za-z_0-9]+)(\s*::\s*[A-Za-z_][A-Za-z_0-9]*)*\b(\s*\*)*|<|>|,)")
        .expect("valid static regex")
});

pub(crate) fn parse_typename(typename: &str) -> i32 {
    // Lot H5: a typename with no matchable token (e.g. `""` or `"!!!"`) used
    // to panic on `.unwrap()`; it now degrades to the unknown-type code `0`.
    let Some(tokens) = RE.captures(typename) else {
        return 0;
    };

    trace!("tokens = {:?}", tokens);

    // Normalize the leading container token by stripping a possible
    // `std::` prefix, so that `std::vector<...>` behaves like `vector<...>`.
    let first = {
        let Some(token) = tokens.get(0) else {
            return 0;
        };
        let token = token.as_str();
        token.strip_prefix("std::").unwrap_or(token).to_string()
    };

    if first == "vector" {
        return 6;
    }

    if first == "set" {
        return 6;
    }

    if first == "map" {
        return 12;
    }

    0
}

pub(crate) fn header_bytes_from_type(
    ty: i32,
    streamer: Option<&Streamer>,
    class_name: &str,
) -> i32 {
    trace!(
        "ty = {} streamer = {} class_name = {}",
        ty,
        match streamer {
            None => {
                "None"
            }
            Some(s) => {
                s.name()
            }
        },
        class_name
    );
    match streamer {
        None => {}
        Some(streamer) => match streamer {
            Streamer::String(s) => match s.element().etype() {
                Enum::Named(a) => match a {
                    EnumNamed::Base => {}
                    EnumNamed::Char => {}
                    EnumNamed::Short => {}
                    EnumNamed::Int => {}
                    EnumNamed::Long => {}
                    EnumNamed::Float => {}
                    EnumNamed::Counter => {}
                    EnumNamed::CharStar => {}
                    EnumNamed::Double => {}
                    EnumNamed::Double32 => {}
                    EnumNamed::LegacyChar => {}
                    EnumNamed::UChar => {}
                    EnumNamed::UShort => {}
                    EnumNamed::UInt => {}
                    EnumNamed::ULong => {}
                    EnumNamed::Bits => {}
                    EnumNamed::Long64 => {}
                    EnumNamed::ULong64 => {}
                    EnumNamed::Bool => {}
                    EnumNamed::Float16 => {}
                    EnumNamed::OffsetL => {}
                    EnumNamed::OffsetP => {}
                    EnumNamed::Object => {}
                    EnumNamed::Any => {}
                    EnumNamed::Objectp => {}
                    EnumNamed::ObjectP => {}
                    EnumNamed::TString => {
                        return 0;
                    }
                    EnumNamed::TObject => {}
                    EnumNamed::TNamed => {}
                    EnumNamed::Anyp => {}
                    EnumNamed::AnyP => {}
                    EnumNamed::AnyPnoVT => {}
                    EnumNamed::STLp => {}
                    EnumNamed::Skip => {}
                    EnumNamed::SkipL => {}
                    EnumNamed::SkipP => {}
                    EnumNamed::Conv => {}
                    EnumNamed::ConvL => {}
                    EnumNamed::ConvP => {}
                    EnumNamed::Stl => {}
                    EnumNamed::STLstring => {}
                    EnumNamed::Streamer => {}
                    EnumNamed::StreamLoop => {}
                    EnumNamed::Cache => {}
                    EnumNamed::Artificial => {}
                    EnumNamed::CacheNew => {}
                    EnumNamed::CacheDelete => {}
                    EnumNamed::NeedObjectForVirtualBaseClass => {}
                    EnumNamed::Missing => {}
                    EnumNamed::OffsetP16 => {}
                },
                Enum::Int(_a) => {}
            },
            Streamer::STLstring(_) => {
                return 6;
            }
            Streamer::BasicType(_) => {}
            Streamer::BasicPointer(_) => {}
            Streamer::ObjectAny(_) => {}
            Streamer::ObjectAnyPointer(_) => {}
            Streamer::Stl(_) => {}
            Streamer::Base(_) => {}
            Streamer::Object(_) => {}
            Streamer::ObjectPointer(_) => {}
        },
    }

    if ty == -1 {
        return parse_typename(class_name);
    } else if ty < EReadWrite::Object {
        if ty > EReadWrite::OffsetP {
            return 1;
        } else {
            return 0;
        }
    } else if ty == EReadWrite::TString {
        return 0;
    } else if ty == EReadWrite::Stl {
        return 6;
    }

    // Lot H5: unknown `ty` values used to hit `todo!()`; return the generic
    // "unknown type" header width `0` instead (matching the unknown/non-STL
    // behavior above) rather than panicking.
    0
}

pub(crate) fn _from_leaftype_to_str(leaftype: i32) -> Option<&'static str> {
    // trace!("leaftype = {}", leaftype);

    trace!(";_from_leaftype_to_str.leaftype:{}", leaftype);

    if leaftype < 0 {
        return None;
    }

    // ROOT's leaf type code normalization (`TLeafElement` constructor,
    // `tree/tree/src/TLeafElement.cxx`): a code strictly above `kOffsetL`
    // (20) and at or below `kOffsetP` (40) is `kOffsetL` + the base type, a
    // code strictly above `kOffsetP` is `kOffsetP` + the base type. The
    // window bounds are strict (`bareType > kOffsetL`, `bareType > kOffsetP`
    // in the C++ source), so base codes like `kBool` (18) and `kFloat16`
    // (19), which sit numerically inside the window, correctly pass through
    // unchanged.
    let leaftype = if leaftype > EReadWrite::OffsetL && leaftype < EReadWrite::OffsetP {
        leaftype - EReadWrite::OffsetL.to_i32()
    } else {
        leaftype
    };

    // trace!("leaftype = {}", leaftype);
    let leaftype = if leaftype > EReadWrite::OffsetP
        && (leaftype - EReadWrite::OffsetP.to_i32()) < EReadWrite::OffsetP
    {
        leaftype - EReadWrite::OffsetP.to_i32()
    } else {
        leaftype
    };

    // assert!(leaftype > 0);

    // trace!("leaftype = {}", leaftype);

    match EReadWrite::from_i32(leaftype) {
        Ok(leaftype) => match leaftype {
            EReadWrite::Char => Some("int8_t"),
            EReadWrite::UChar => Some("uint8_t"),

            EReadWrite::Short => Some("int16_t"),
            EReadWrite::UShort => Some("uint16_t"),

            EReadWrite::Int => Some("int32_t"),
            EReadWrite::Counter => Some("int32_t"),
            EReadWrite::UInt | EReadWrite::Bits => Some("uint32_t"),

            // ROOT's `kLong` (4) / `kULong` (14): the 64-bit codes
            // (`TLeafElement` size switch, `tree/tree/src/TLeafElement.cxx`:
            // `kLong_t`/`kULong_t` fall in the `fLenType = 8` group) are
            // 64-bit legacy aliases, hence `int64_t` / `uint64_t` (ROOT's
            // `TDataType.h` maps `kLong_t` to `Long64_t`).
            EReadWrite::Long => Some("int64_t"),
            EReadWrite::ULong => Some("uint64_t"),

            // ROOT's 64-bit leaf type codes (`kLong64` = 16 / `kULong64` =
            // 17): the leaf type code ROOT writes for a `Long64_t` /
            // `ULong64_t` data member (`TLeafElement` constructor,
            // `tree/tree/src/TLeafElement.cxx`).
            EReadWrite::Long64 => Some("int64_t"),
            EReadWrite::ULong64 => Some("uint64_t"),

            // ROOT's `kBool` (18): the leaf type code ROOT writes for a
            // `Bool_t` data member (probe: split `flag` child leaf
            // `fType` = 18).
            EReadWrite::Bool => Some("bool"),

            EReadWrite::Float => Some("float"),
            EReadWrite::Double => Some("double"),
            EReadWrite::Double32 => Some("Double32_t"),
            EReadWrite::Float16 => Some("Float16_t"),
            EReadWrite::CharStar => Some("char*"),

            EReadWrite::TString => Some("TString"),

            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn replace_string(s: &str, from: &str, to: &str) -> String {
    let mut ret = String::new();
    let indices: Vec<_> = s.match_indices(from).collect();
    let mut g_indices = Vec::new();
    let chars = s.chars().collect::<Vec<_>>();
    for (i, _) in indices.iter() {
        let start = { if *i == 0 { None } else { chars.get(*i - 1) } };

        let end = chars.get(*i + from.len());

        match (start, end) {
            (Some(start), Some(end)) => {
                if start.is_alphabetic() || end.is_alphabetic() {
                    continue;
                } else {
                    g_indices.push(*i);
                }
            }
            (Some(start), None) => {
                if start.is_alphabetic() {
                    continue;
                } else {
                    g_indices.push(*i);
                }
            }
            (None, Some(end)) => {
                if end.is_alphabetic() {
                    continue;
                } else {
                    g_indices.push(*i);
                }
            }
            (None, None) => {
                g_indices.push(*i);
            }
        }
    }

    let mut last_end = 0;

    for start in g_indices.iter() {
        let start = *start;
        ret.push_str(&s[last_end..start]);
        ret.push_str(to);
        last_end = start + from.len();
    }
    ret.push_str(&s[last_end..s.len()]);

    ret
}

/// change c++ typename from "int" to int32_t and so on
pub(crate) fn clean_type_name<T: AsRef<str>>(ty: T) -> String {
    let ret = ty.as_ref().to_string().replace("unsigned int", "uint32_t");
    let ret = replace_string(&ret, "int", "int32_t");
    // undo change (uint32_t -> uint32_t32_t)
    let ret = ret.replace("uint32_t32_t", "uint32_t");
    // undo change (int32_t -> int32_t32_t)
    let ret = ret.replace("int32_t32_t", "int32_t");
    let ret = ret.replace("uint32_t16_t", "uint16_t");
    let ret = ret.replace("uint32_t8_t", "uint8_t");
    let ret = ret.replace("int32_t16_t", "int16_t");
    let ret = ret.replace("int32_t8_t", "int8_t");
    let ret = ret.replace("int32_t64_t", "int64_t");

    let ret = ret.replace("unsigned short", "uint16_t");
    let ret = ret.replace("short", "int16_t");

    let ret = ret.replace("unsigned long", "uint64_t");
    let ret = ret.replace("long", "int64_t");

    ret.replace(' ', "")
}

/// Convert C++ templated name to a rust one
/// Example vector<int> -> Vec<i32>
pub(crate) fn type_name_cpp_to_rust(ty: &str) -> String {
    let ty = clean_type_name(ty);
    let ret = ty.replace("string", "String");
    let ret = ret.replace("vector", "Vec");
    let ret = ret.replace("map", "HashMap");
    let mut ret = ret.replace("set", "HashSet");

    let replaces = [
        ("uint64_t", "u64"),
        ("int64_t", "i64"),
        ("uint32_t", "u32"),
        ("int32_t", "i32"),
        ("uint16_t", "u16"),
        ("int16_t", "i16"),
        ("uint8_t", "u8"),
        ("int8_t", "i8"),
        ("float", "f32"),
        ("double", "f64"),
        ("bool", "bool"),
    ];

    for (cpp, rust) in replaces.iter() {
        ret = ret.replace(cpp, rust);

        //i32[] -> Slice<i32>
        let cpp_s = format!("{}[]", rust);
        let rust_s = format!("Slice<{}>", rust);
        ret = ret.replace(cpp_s.as_str(), rust_s.as_str());

        let start = &format!("{}[", rust);
        let end = "]";
        // trace!("ty = {} -> ret = {}", ty, ret);
        if let Some(start) = ret.find(start) {
            let start = start + rust.len() + 1;
            // trace!("\tstart = {}", start);

            // Lot H5: unclosed brackets (e.g. `"int["`) used to panic on
            // `.unwrap()`; chained `if let` guards leave the string untouched
            // when the array extent cannot be located.
            if let Some(right) = ret.get(start..)
                && !right.starts_with(']')
            {
                // trace!("\tright = {}", right);
                if let Some(end) = right.find(end) {
                    // trace!("\t\tend = {}", end);
                    if let Some(inner) = ret.get(start..(end + start)) {
                        // trace!("\t\tinner = {}", inner);
                        let rust_s = format!("{}[{}]", rust, inner);
                        let rust_o = format!("[{};{}]", rust, inner);
                        // trace!("\t\trust_s = {}", rust_s);
                        ret = ret.replace(rust_s.as_str(), rust_o.as_str());
                    }
                }
            }
        }
    }

    ret.replace("char*", "String")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lot H5: malformed / unknown inputs must degrade safely without
    /// panicking: `parse_typename` returns the unknown-type code `0` for
    /// strings the token regex cannot match, `type_name_cpp_to_rust` leaves
    /// unclosed brackets untouched, and `header_bytes_from_type` returns `0`
    /// on the unknown-`ty` fallback instead of hitting `todo!()`.
    #[test]
    fn malformed_inputs_do_not_panic() {
        // No token matchable by the regex: no panic, code 0.
        assert_eq!(parse_typename(""), 0);
        assert_eq!(parse_typename("!!!"), 0);

        // Unclosed bracket: no panic; the array extent is simply not
        // converted (the well-formed `"int[10]"` path keeps working).
        let _ = type_name_cpp_to_rust("int[");
        assert_eq!(type_name_cpp_to_rust("int[10]"), "[i32;10]");

        // Unknown `ty` (>= EReadWrite::Object, not TString/Stl): the trailing
        // `todo!()` used to panic; it now returns the generic width `0`.
        let unknown_ty = EReadWrite::Object.to_i32() + 100;
        assert_eq!(header_bytes_from_type(unknown_ty, None, "MyClass"), 0);
        // ty == -1 falls through to parse_typename on the class name.
        assert_eq!(header_bytes_from_type(-1, None, "vector<int>"), 6);
    }

    #[test]
    fn test_from_leaftype_to_str_new_arms() -> anyhow::Result<()> {
        assert_eq!(
            _from_leaftype_to_str(EReadWrite::CharStar.to_i32()),
            Some("char*")
        );
        assert_eq!(
            _from_leaftype_to_str(EReadWrite::Double32.to_i32()),
            Some("Double32_t")
        );
        assert_eq!(
            _from_leaftype_to_str(EReadWrite::Float16.to_i32()),
            Some("Float16_t")
        );
        assert_eq!(
            _from_leaftype_to_str(EReadWrite::Counter.to_i32()),
            Some("int32_t")
        );
        Ok(())
    }

    #[test]
    fn test_parse_typename_std_prefixes() -> anyhow::Result<()> {
        assert_eq!(parse_typename("vector<int>"), 6);
        assert_eq!(parse_typename("std::vector<int>"), 6);
        assert_eq!(parse_typename("std::vector<std::vector<double>>"), 6);
        assert_eq!(parse_typename("std::set<int>"), 6);
        assert_eq!(parse_typename("map<int, double>"), 12);
        assert_eq!(parse_typename("std::map<int, double>"), 12);
        assert_eq!(parse_typename("MyClass"), 0);
        Ok(())
    }

    #[test]
    fn test_replace_string() -> anyhow::Result<()> {
        let s = "int";
        let from = "int";
        let to = "int32_t";
        assert_eq!(replace_string(s, from, to), "int32_t");

        let s = "unsigned int";
        let from = "unsigned int";
        let to = "uint32_t";
        assert_eq!(replace_string(s, from, to), "uint32_t");

        let s = "Point";
        let from = "int";
        let to = "uint32_t";
        assert_eq!(replace_string(s, from, to), "Point");

        let s = "vector<int>";
        let from = "int";
        let to = "int32_t";
        assert_eq!(replace_string(s, from, to), "vector<int32_t>");

        Ok(())
    }

    #[test]
    fn test_clean_type_name() -> anyhow::Result<()> {
        let dirties_clean = [
            ("vector<long>", "vector<int64_t>"),
            ("vector<long>", "vector<int64_t>"),
            ("vector<int>", "vector<int32_t>"),
            ("vector<set<int>>", "vector<set<int32_t>>"),
            ("vector<unsigned int>", "vector<uint32_t>"),
            ("vector<short>", "vector<int16_t>"),
            ("vector<unsigned short>", "vector<uint16_t>"),
            ("int[10]", "int32_t[10]"),
            ("unsigned int[10]", "uint32_t[10]"),
            ("Point", "Point"),
        ];

        dirties_clean.iter().for_each(|(dirty, clean)| {
            assert_eq!(clean_type_name(dirty), *clean);
            assert_eq!(clean_type_name(dirty), clean_type_name(clean));
            assert_eq!(clean_type_name(clean_type_name(dirty).as_str()), *clean);
        });

        Ok(())
    }

    #[test]
    fn test_clean_type_to_rust() -> anyhow::Result<()> {
        let names = [
            ("int8_t", "i8"),
            ("vector<int>", "Vec<i32>"),
            ("vector<set<int>>", "Vec<HashSet<i32>>"),
            ("vector<unsigned int>", "Vec<u32>"),
            ("vector<short>", "Vec<i16>"),
            ("vector<unsigned short>", "Vec<u16>"),
            ("int[10]", "[i32;10]"),
            ("vector<int[10]>", "Vec<[i32;10]>"),
            ("int[]", "Slice<i32>"),
            ("unsigned int[10]", "[u32;10]"),
        ];

        names.iter().for_each(|(cpp, rust)| {
            assert_eq!(type_name_cpp_to_rust(cpp), *rust);
            // assert_eq!(clean_type_name(cpp), clean_type_name(rust));
            // assert_eq!(clean_type_name(clean_type_name(cpp).as_str()), *rust);
        });

        Ok(())
    }
}
