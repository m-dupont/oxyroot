use crate::root::traits;
use crate::rtypes::FactoryItemRead;
use crate::rtypes::factory::{Factory, FactoryBuilder};
use crate::{Object, RBuffer, Unmarshaler, rbase};
use log::trace;
use std::collections::HashMap;

#[derive(Eq, Hash, PartialEq)]
pub enum Key {
    String(String),
}

#[derive(Default)]
pub struct TMap {
    name: Option<String>,
    obj: rbase::Object,
    objs: HashMap<Key, Box<dyn FactoryItemRead>>,
}

impl TMap {
    pub fn get<T: 'static>(&self, key: &Key) -> Option<&T> {
        self.objs.get(key).and_then(|v| v.downcast_ref::<T>().ok())
    }
}

impl FactoryBuilder for TMap {
    fn register(factory: &mut Factory) {
        let f = || {
            let v = TMap::default();
            let b: Box<dyn FactoryItemRead> = Box::new(v);
            b
        };

        factory.add("TMap", f);
    }
}

impl Object for TMap {
    fn class(&self) -> &'_ str {
        "TMap"
    }
}

impl traits::Named for TMap {
    fn name(&self) -> &'_ str {
        match &self.name {
            None => "TMap",
            Some(s) => s,
        }
    }

    fn title(&self) -> &'_ str {
        "A (key,value) map"
    }
}

impl Unmarshaler for TMap {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        if hdr.vers > 2 {
            r.read_object(&mut self.obj)?;
        }

        if hdr.vers > 1 {
            self.name = Some(r.read_string()?.to_string());
        }

        let nobjs = r.read_i32()?;

        trace!(";TMap.unmarshal.nobjs={}", nobjs);

        if nobjs < 0 {
            return Err(crate::rbytes::Error::Format(format!(
                "TMap::unmarshal: negative entry count {nobjs}"
            )));
        }

        for _ in 0..nobjs {
            let key = r.read_object_any_into()?.ok_or_else(|| {
                crate::rbytes::Error::Format("TMap::unmarshal: null key object".to_string())
            })?;
            trace!(";TMap.unmarshal.key={:?}", key);

            let value = r.read_object_any_into()?.ok_or_else(|| {
                crate::rbytes::Error::Format("TMap::unmarshal: null value object".to_string())
            })?;

            match key.class() {
                "TObjString" => {
                    let key = key
                        .downcast_ref::<crate::rbase::TObjString>()
                        .map_err(|_| {
                            crate::rbytes::Error::Format(
                                "TMap::unmarshal: key is not a TObjString".to_string(),
                            )
                        })?;
                    self.objs.insert(Key::String(key.to_string()), value);
                }
                _ => {
                    return Err(crate::rbytes::Error::Format(format!(
                        "TMap::unmarshal: unsupported key class `{}`",
                        key.class()
                    )));
                }
            }
        }

        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::{Key, TMap};
    use crate::Marshaler;
    use crate::rbase::TObjString;
    use crate::rbytes::consts::{kByteCountMask, kNewClassTag};
    use crate::rbytes::rbuffer::RBuffer;
    use crate::rbytes::wbuffer::WBuffer;
    use crate::rbytes::{Error, Unmarshaler};

    /// Write one version-1 object-any tag frame for `obj` under the
    /// factory class name `class`:
    /// `[masked byte count][kNewClassTag][cstring class][marshalled object]`.
    ///
    /// This mirrors `RBuffer::read_object_any_impl`'s version-1 branch: the
    /// first u32 carries the masked byte count (so `bcnt & kByteCountMask != 0`
    /// and `bcnt != kNewClassTag`), then the `kNewClassTag` is read back as
    /// the tag. The masked count covers everything AFTER the count field —
    /// `kNewClassTag (4) + cstring class + marshalled object` — exactly like
    /// `WBuffer::write_object_any` / `write_class` produce for a factory
    /// record. `obj.marshal` writes the object's own header (its own masked
    /// count + version), read back by `read_header`.
    fn write_obj_any_frame(w: &mut WBuffer, class: &str, obj: &impl Marshaler) {
        let start = w.pos();
        // masked byte count placeholder (patched after the frame is written)
        w.write_u32(0).unwrap();
        w.write_u32(kNewClassTag as u32).unwrap();
        w.write_cstring(class).unwrap();
        obj.marshal(w).unwrap();
        // The count covers every byte after the count field: tag (4) + cstring
        // + object, plus the 4 count bytes (ROOT SetByteCount semantics).
        let bcnt = ((w.pos() - start + 4) as u32) | (kByteCountMask as u32);
        w.write_in_place(&bcnt.to_be_bytes(), start as usize)
            .unwrap();
    }

    /// Like [`write_obj_any_frame`], but the object payload is pre-serialized
    /// raw bytes (already marshalled, e.g. an empty `TList` body built by
    /// hand) instead of a `Marshaler`.
    fn write_obj_any_frame_raw(w: &mut WBuffer, class: &str, payload: &[u8]) {
        let start = w.pos();
        // masked byte count placeholder (patched after the frame is written)
        w.write_u32(0).unwrap();
        w.write_u32(kNewClassTag as u32).unwrap();
        w.write_cstring(class).unwrap();
        w.write_array_u8(payload).unwrap();
        // The count covers every byte after the count field: tag (4) + cstring
        // + payload, plus the 4 count bytes (ROOT SetByteCount semantics).
        let bcnt = ((w.pos() - start + 4) as u32) | (kByteCountMask as u32);
        w.write_in_place(&bcnt.to_be_bytes(), start as usize)
            .unwrap();
    }

    /// Build a `TMap` stream: header (version 1, no name) + `nobjs` +
    /// `nobjs * 2` object-any frames (key, value), all keyed/valued by the
    /// same `TObjString`.
    ///
    /// The entry frames are built into their own buffer first so the TMap
    /// header's masked byte count can be computed exactly. `TMap::unmarshal`
    /// does NOT call `check_header`, so the count only needs the
    /// `kByteCountMask` bit set (which `read_header` requires to read the
    /// version from the second u16); the exact count is written anyway.
    fn tmap_bytes(nobjs: i32, s: &TObjString) -> Vec<u8> {
        // Build the entry frames (nobjs key/value pairs) in their own buffer.
        let mut body = WBuffer::new(0);
        for _ in 0..nobjs {
            write_obj_any_frame(&mut body, "TObjString", s);
            write_obj_any_frame(&mut body, "TObjString", s);
        }
        let body = body.buffer();

        // TMap header: masked byte count (covering everything after the count
        // field: version (2) + nobjs (4) + frames) + version 1.
        let total = 2 + 4 + body.len();
        let mut out = Vec::with_capacity(4 + total);
        out.extend_from_slice(&((total as u32) | (kByteCountMask as u32)).to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&nobjs.to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// A negative entry count must return `Err(Error::Format)` instead of
    /// looping forever or panicking.
    #[test]
    fn tmap_negative_count_returns_error() {
        let mut w = WBuffer::new(0);
        // TMap header: masked byte count + version 1.
        w.write_u32((2 + 4) as u32 | (kByteCountMask as u32))
            .unwrap();
        w.write_u16(1).unwrap();
        w.write_i32(-1).unwrap();
        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let mut m = TMap::default();
        let err = m.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// A well-formed `TMap` unmarshals and `get` round-trips the entry.
    #[test]
    fn tmap_roundtrip_ok() {
        let bytes = tmap_bytes(1, &TObjString::new("v"));
        let mut r = RBuffer::new(&bytes, 0);
        let mut m = TMap::default();
        m.unmarshal(&mut r).unwrap();
        let got: &TObjString = m.get(&Key::String("v".to_string())).unwrap();
        assert_eq!(got.as_str(), "v");
    }

    /// `get` with a mismatched type must return `None` instead of panicking.
    #[test]
    fn tmap_get_wrong_type_returns_none() {
        let bytes = tmap_bytes(1, &TObjString::new("v"));
        let mut r = RBuffer::new(&bytes, 0);
        let mut m = TMap::default();
        m.unmarshal(&mut r).unwrap();
        // The stored value is a TObjString, not a ReaderList.
        assert!(
            m.get::<crate::rcont::list::ReaderList>(&Key::String("v".to_string()))
                .is_none()
        );
        // A missing key also returns None.
        assert!(
            m.get::<TObjString>(&Key::String("missing".to_string()))
                .is_none()
        );
    }

    /// An entry whose key class is not `TObjString` must return
    /// `Err(Error::Format)` instead of hitting `unimplemented!()`. The key
    /// frame is a well-formed empty `TList` (registered; unmarshals to a
    /// `ReaderList` whose class is "TList"), so the unsupported-key arm is
    /// reached.
    #[test]
    fn tmap_unsupported_key_class_returns_error() {
        use crate::rvers;

        // Build a well-formed empty TList payload: header (masked count +
        // version rvers::LIST = 5, which satisfies ReaderList's min-3 bound),
        // then the TObject, the name string (empty) and the item count (0).
        // The masked count must carry the kByteCountMask bit so read_header
        // reads the version from the second u16 (bytes 4..6).
        let list_payload = {
            let mut b = WBuffer::new(0);
            // rbase::Object: version (skip_version reads the i16 = 1) + id +
            // bits.
            b.write_u16(crate::rvers::OBJECT as u16).unwrap();
            b.write_u32(0).unwrap(); // id
            b.write_u32(0x300_0000).unwrap(); // bits (K_IS_REFERENCED clear)
            b.write_u8(0).unwrap(); // name string: empty
            b.write_i32(0).unwrap(); // item count: 0
            b.buffer()
        };
        let mut list_body = WBuffer::new(0);
        list_body
            .write_u32((list_payload.len() as u32) | (kByteCountMask as u32))
            .unwrap();
        list_body.write_u16(rvers::LIST as u16).unwrap();
        list_body.write_array_u8(&list_payload).unwrap();
        let list_body = list_body.buffer();

        // Build the entry frames in their own buffer: key = a well-formed
        // TList frame, value = a TObjString frame.
        let mut body = WBuffer::new(0);
        write_obj_any_frame_raw(&mut body, "TList", &list_body);
        write_obj_any_frame(&mut body, "TObjString", &TObjString::new("v"));
        let body = body.buffer();

        let total = 2 + 4 + body.len();
        let mut out = Vec::with_capacity(4 + total);
        out.extend_from_slice(&((total as u32) | (kByteCountMask as u32)).to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&1i32.to_be_bytes());
        out.extend_from_slice(&body);

        let mut r = RBuffer::new(&out, 0);
        let mut m = TMap::default();
        let err = m.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// A null key object (tag 0) must return `Err(Error::Format)` instead of
    /// unwrapping `None`.
    #[test]
    fn tmap_null_key_returns_error() {
        // TMap header (masked count + version 1) + nobjs=1 + null key tag (0).
        let mut w = WBuffer::new(0);
        w.write_u32((2 + 4 + 4) as u32 | (kByteCountMask as u32))
            .unwrap();
        w.write_u16(1).unwrap();
        w.write_i32(1).unwrap();
        // null object-any tag
        w.write_u32(0).unwrap();
        let bytes = w.buffer();

        let mut r = RBuffer::new(&bytes, 0);
        let mut m = TMap::default();
        let err = m.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }
}
