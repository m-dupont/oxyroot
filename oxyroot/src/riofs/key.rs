use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{Marshaler, StreamerInfoContext, Unmarshaler};
use crate::riofs::consts::kStartBigFile;
use crate::riofs::file::{RootFileReader, RootFileWriter};
use crate::riofs::utils::datetime_to_u32;
use crate::riofs::{Result, utils};
use crate::root::traits::{Named, datime_sizeof, tstring_sizeof};
use crate::root::{objects, traits};
use crate::rtypes::FactoryItemRead;
use crate::rtypes::factory::FactoryItemWrite;
use crate::{RootFile, rtypes};
use crate::{rcompress, riofs, rvers};
use chrono::{DateTime, Utc};
use log::trace;
use std::fmt;
use std::fmt::Debug;

// pub struct KeyObject(Option<Box<dyn OBJECT>>);

impl fmt::Debug for objects::Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OBJECT")
            .field("class", &self.class())
            .finish()
        // Ok(())
    }
}

/// Lightweight metadata for a ROOT `TKey` entry in a [`RootFile`](crate::RootFile).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    name: String,
    title: String,
    class: String,
    cycle: i16,
    obj_len: i32,
    n_bytes: i32,
}

impl KeyInfo {
    /// Key name (e.g. `"mytree"`, `"h1"`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Key title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// ROOT class name (e.g. `"TTree"`, `"TH1D"`).
    pub fn class(&self) -> &str {
        &self.class
    }

    /// ROOT key cycle number.
    pub fn cycle(&self) -> i16 {
        self.cycle
    }

    /// Uncompressed object length in bytes.
    pub fn obj_len(&self) -> i32 {
        self.obj_len
    }

    /// Total compressed key + payload length on disk in bytes.
    pub fn n_bytes(&self) -> i32 {
        self.n_bytes
    }
}

impl From<&Key> for KeyInfo {
    fn from(k: &Key) -> Self {
        Self {
            name: k.name.clone(),
            title: k.title.clone(),
            class: k.class.clone(),
            cycle: k.cycle,
            obj_len: k.obj_len,
            n_bytes: k.n_bytes,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Key {
    rvers: i16,
    // version of the KEY struct
    n_bytes: i32,
    // number of bytes for the compressed object+key
    obj_len: i32,
    // length of uncompressed object
    datetime: DateTime<Utc>,
    // Date/Time when the object was written
    key_len: i32,
    // number of bytes for the KEY struct
    cycle: i16, // cycle number of the object

    // address of the object on file (points to KEY.bytes)
    // this is a redundant information used to cross-check
    // the data base integrity
    seek_key: i64,
    seek_pdir: i64, // pointer to the directory supporting this object

    class: String,
    // object class name
    name: String,
    // name of the object
    title: String, // title of the object

    // number of bytes left in current segment
    left: i32,

    buffer: Vec<u8>, // buffer of the KEY's value
}

impl Default for Key {
    fn default() -> Self {
        Key {
            rvers: rvers::KEY,
            n_bytes: 0,
            obj_len: 0,
            datetime: utils::now(),
            key_len: 0,
            cycle: 1,
            seek_key: 100,
            seek_pdir: 0,
            left: 0,
            class: String::new(),
            name: String::new(),
            title: String::new(),
            buffer: Vec::new(),
        }
    }
}

impl Unmarshaler for Key {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let _beg = r.pos();
        trace!(";KEY.unmarshal.a{_beg}.beg: {}", _beg);
        let n_bytes = r.read_i32()?;

        if n_bytes < 0 {
            self.n_bytes = n_bytes;
            self.class = String::from("[GAP]");
            return Ok(());
        }

        let rvers = r.read_i16()?;
        trace!(";KEY.unmarshal.a{_beg}.rvers: {}", rvers);
        let obj_len = r.read_i32()?;
        let timestamp = r.read_u32()? as i64;
        let datetime = DateTime::from_timestamp(timestamp, 0).ok_or_else(|| {
            crate::rbytes::Error::Format(format!("KEY: invalid datetime timestamp {}", timestamp))
        })?;
        let key_len = r.read_i16()? as i32;
        let cycle = r.read_i16()?;

        trace!(";KEY.unmarshal.a{_beg}.key_len: {}", key_len);
        trace!(";KEY.unmarshal.a{_beg}.key_len: {}", key_len);

        let is_big_file = rvers > 1000;
        trace!(";KEY.unmarshal.a{_beg}.is_big_file: {}", is_big_file);
        let seek_key = if is_big_file {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };
        trace!(";KEY.unmarshal.a{_beg}.seek_key:{:?}", seek_key);
        let seek_pdir = if is_big_file {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };

        let class = r.read_string()?.to_string();

        let name = r.read_string()?.to_string();
        let title = r.read_string()?.to_string();

        // todo!();

        self.rvers = rvers;
        self.n_bytes = n_bytes;
        self.obj_len = obj_len;
        self.datetime = datetime;
        self.key_len = key_len;
        self.cycle = cycle;
        self.seek_key = seek_key;
        self.seek_pdir = seek_pdir;
        self.class = class;
        self.name = name;
        self.title = title;
        Ok(())
    }
}

impl Marshaler for Key {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let beg = w.pos();
        trace!(";KEY.marshal.{beg}.beg:{:?}", beg);
        trace!(";KEY.marshal.{beg}.n_bytes:{:?}", self.n_bytes);
        trace!(";KEY.marshal.{beg}.seek_key:{:?}", self.seek_key);
        w.write_i32(self.n_bytes)?;

        if self.n_bytes < 0 {
            return Err(crate::rbytes::Error::Format(format!(
                "KEY::marshal: n_bytes < 0 ({})",
                self.n_bytes
            )));
        }

        let rvers = if self.seek_key > kStartBigFile && self.rvers < 1000 {
            self.rvers + 1000
        } else {
            self.rvers
        };

        trace!(";KEY.marshal.{beg}.rvers:{:?}", rvers);
        w.write_i16(rvers)?;
        trace!(";KEY.marshal.{beg}.obj_len:{:?}", self.obj_len);
        w.write_i32(self.obj_len)?;
        w.write_u32(datetime_to_u32(self.datetime))?;
        trace!(";KEY.marshal.{beg}.key_len:{:?}", self.key_len);
        w.write_i16(self.key_len as i16)?;
        trace!(";KEY.marshal.{beg}.cycle:{:?}", self.cycle);
        w.write_i16(self.cycle)?;

        if rvers > 1000 {
            w.write_i64(self.seek_key)?;
            w.write_i64(self.seek_pdir)?;
        } else {
            w.write_i32(self.seek_key as i32)?;
            w.write_i32(self.seek_pdir as i32)?;
        }

        trace!(";KEY.marshal.{beg}.seek_key:{:?}", self.seek_key);
        trace!(";KEY.marshal.{beg}.seek_pdir:{:?}", self.seek_pdir);
        trace!(";KEY.marshal.{beg}.class:{:?}", self.class);
        w.write_string(&self.class)?;
        trace!(";KEY.marshal.{beg}.name:{:?}", self.name);
        w.write_string(&self.name)?;
        trace!(";KEY.marshal.{beg}.title:{:?}", self.title);
        w.write_string(&self.title)?;

        trace!(";KEY.marshal.{beg}.buf:{:?}", w);

        let end = w.pos();
        trace!(";KEY.marshal.{beg}.end:{:?}", end);

        Ok(end - beg)
    }
}

impl traits::Object for Key {
    fn class(&self) -> &'_ str {
        &self.class
    }
}

impl Named for Key {
    fn name(&self) -> &'_ str {
        &self.name
    }

    fn title(&self) -> &'_ str {
        &self.title
    }
}

impl Key {
    pub(crate) fn new(
        name: String,
        title: String,
        class: String,
        obj_len: i32,
        f: &mut RootFile,
    ) -> Result<Self> {
        let seek_pdir = f.dir_info().seek_dir;
        Self::new_in_dir(name, title, class, obj_len, f, seek_pdir)
    }

    pub(crate) fn new_in_dir(
        name: String,
        title: String,
        class: String,
        obj_len: i32,
        f: &mut RootFile,
        seek_pdir: i64,
    ) -> Result<Self> {
        let is_big = f.use_big_keys() || seek_pdir > f.big_file_threshold();
        let mut key = Key {
            key_len: key_len_for(&name, &title, &class, is_big),
            name,
            title,
            class,
            obj_len,

            ..Default::default()
        };
        key.n_bytes = key.obj_len + key.key_len;
        let eof = f.end();
        if obj_len > 0 {
            key.seek_key = eof;
            f.set_end(key.seek_key + key.n_bytes as i64)?;
        }
        if is_big {
            key.rvers += 1000;
        }

        key.seek_pdir = seek_pdir;

        Ok(key)
    }

    pub(crate) fn new_from_buffer(
        name: String,
        title: String,
        class: String,
        cycle: i16,
        buf: Vec<u8>,
        f: &mut RootFile,
    ) -> Result<Self> {
        let seek_pdir = f.dir_info().seek_dir;
        Self::new_from_buffer_in_dir(name, title, class, cycle, buf, f, seek_pdir)
    }

    pub(crate) fn new_from_buffer_in_dir(
        name: String,
        title: String,
        class: String,
        cycle: i16,
        buf: Vec<u8>,
        f: &mut RootFile,
        seek_pdir: i64,
    ) -> Result<Self> {
        let obj_len = buf.len() as i32;
        let compressed = rcompress::compress(buf, f.raw_compression())?;
        Self::new_from_precompressed_buffer_in_dir(
            name,
            title,
            class,
            cycle,
            (obj_len, compressed),
            f,
            seek_pdir,
        )
    }

    pub(crate) fn new_from_precompressed_buffer(
        name: String,
        title: String,
        class: String,
        cycle: i16,
        payload: (i32, Vec<u8>),
        f: &mut RootFile,
    ) -> Result<Self> {
        let seek_pdir = f.dir_info().seek_dir;
        Self::new_from_precompressed_buffer_in_dir(name, title, class, cycle, payload, f, seek_pdir)
    }

    pub(crate) fn new_from_precompressed_buffer_in_dir(
        name: String,
        title: String,
        class: String,
        cycle: i16,
        payload: (i32, Vec<u8>),
        f: &mut RootFile,
        seek_pdir: i64,
    ) -> Result<Self> {
        let (obj_len, compressed) = payload;
        let indent = name.clone() + "-" + &name;
        trace!(";KEY.new_from_buffer.{indent}.f.end:{:?}", f.end());
        let is_big = f.use_big_keys() || seek_pdir > f.big_file_threshold();
        let key_len = key_len_for(&name, &title, &class, is_big);
        let mut key = Key {
            key_len,
            name,
            title,
            class,
            cycle,
            obj_len,
            n_bytes: key_len + obj_len,
            seek_key: f.end(),
            seek_pdir,
            ..Default::default()
        };

        if is_big {
            key.rvers += 1000;
        }

        key.buffer = compressed;
        key.n_bytes = key.key_len + key.buffer.len() as i32;
        f.set_end(key.seek_key + key.n_bytes as i64)?;

        trace!(
            ";KEY.new_from_buffer.{indent}.key.seek_key:{:?}",
            key.seek_key
        );
        trace!(
            ";KEY.new_from_buffer.{indent}.key.obj_len:{:?}",
            key.obj_len
        );
        trace!(
            ";KEY.new_from_buffer.{indent}.key.seek_pdir:{:?}",
            key.seek_pdir
        );
        trace!(";KEY.new_from_buffer.{indent}.key.cycle:{:?}", key.cycle);
        trace!(";KEY.new_from_buffer.{indent}.key.title:{:?}", key.title());

        Ok(key)
    }

    pub(crate) fn new_key_for_basket_internal(
        name: String,
        title: String,
        class: String,
        cycle: i16,
        f: &RootFile,
        seek_pdir: i64,
    ) -> Self {
        let is_big = f.use_big_keys() || seek_pdir > f.big_file_threshold();
        let mut key = Key {
            key_len: key_len_for(&name, &title, &class, is_big),
            name,
            title,
            class,
            cycle,
            seek_pdir,
            ..Default::default()
        };
        key.n_bytes = key.key_len;

        if is_big {
            key.rvers += 1000;
        }

        trace!(";KEY.new_key_for_basket_internal.key:{:?}", key);
        key
    }

    pub(crate) fn new_from_object_in_dir<T>(
        name: &str,
        title: &str,
        class: &str,
        obj: &T,
        f: &mut RootFile,
        seek_pdir: i64,
    ) -> Result<Self>
    where
        T: FactoryItemWrite,
    {
        trace!(";KEY.new_from_object.name:{:?}", name);
        trace!(";KEY.new_from_object.title:{:?}", title);
        trace!(";KEY.new_from_object.class:{:?}", class);

        let is_big = f.use_big_keys() || seek_pdir > f.big_file_threshold();
        let key_len = key_len_for(name, title, class, is_big);
        trace!(";KEY.new_from_object.key_len:{:?}", key_len);

        let mut buf = WBuffer::new(key_len as u32);
        obj.marshal(&mut buf)?;
        let obj_len = buf.len() as i32;
        trace!(";KEY.new_from_object.obj_len:{:?}", obj_len);

        let mut key = Key {
            n_bytes: key_len + obj_len,
            key_len,
            obj_len,
            cycle: 1,
            class: class.to_string(),
            name: name.to_string(),
            title: title.to_string(),
            seek_key: f.end(),
            seek_pdir,

            ..Default::default()
        };

        if is_big {
            key.rvers += 1000;
        }
        trace!(
            ";KEY.new_from_object.buf.len.before_compression:{:?}",
            buf.len()
        );
        let buf = rcompress::compress(buf.buffer(), f.raw_compression())?;
        trace!(
            ";KEY.new_from_object.buf.len.after_compression:{:?}",
            buf.len()
        );
        key.buffer = buf;
        key.n_bytes = key.key_len + key.buffer.len() as i32;

        f.set_end(key.seek_key + key.n_bytes as i64)?;
        Ok(key)
    }

    pub(crate) fn set_buffer(&mut self, buffer: Vec<u8>, update_obj_len: bool) {
        self.buffer = buffer;
        if update_obj_len {
            self.obj_len = self.buffer.len() as i32;
        }
    }

    pub(crate) fn obj_len(&self) -> i32 {
        self.obj_len
    }

    #[cfg(test)]
    pub(crate) fn test_with_lens(key_len: i32, n_bytes: i32, obj_len: i32) -> Self {
        Self {
            key_len,
            n_bytes,
            obj_len,
            ..Default::default()
        }
    }

    pub(crate) fn is_compressed(&self) -> bool {
        self.obj_len != self.n_bytes - self.key_len
    }

    /// Extract the uncompressed payload from an already-read full basket
    /// buffer (`[key header (key_len)][payload]`) without issuing a second
    /// `read_at` call.
    ///
    /// For compressed keys, `raw_buf` is left allocated so the caller can
    /// reuse it as a scratch buffer across baskets. For uncompressed keys,
    /// `raw_buf` is moved out, stripped of its header, and returned directly
    /// with no second allocation.
    pub(crate) fn payload_from_raw_basket(&self, raw_buf: &mut Vec<u8>) -> Result<Vec<u8>> {
        let key_len = usize::try_from(self.key_len)
            .map_err(|_| riofs::Error::Format(format!("negative key_len {}", self.key_len)))?;
        let obj_len = usize::try_from(self.obj_len)
            .map_err(|_| riofs::Error::Format(format!("negative obj_len {}", self.obj_len)))?;
        let n_bytes = usize::try_from(self.n_bytes)
            .map_err(|_| riofs::Error::Format(format!("negative n_bytes {}", self.n_bytes)))?;
        let src_len = n_bytes.checked_sub(key_len).ok_or_else(|| {
            riofs::Error::Format(format!("key_len ({key_len}) exceeds n_bytes ({n_bytes})"))
        })?;
        let end = key_len.checked_add(src_len).ok_or_else(|| {
            riofs::Error::Format(format!(
                "basket payload range overflow: key_len={key_len}, src_len={src_len}"
            ))
        })?;
        let payload = raw_buf.get(key_len..end).ok_or_else(|| {
            riofs::Error::Format(format!(
                "basket buffer too short ({} bytes) for key_len={key_len}, src_len={src_len}",
                raw_buf.len()
            ))
        })?;

        if self.is_compressed() {
            let mut out = vec![0; obj_len];
            rcompress::decompress(&mut out, payload)?;
            return Ok(out);
        }

        let mut owned = std::mem::take(raw_buf);
        owned.drain(..key_len);
        owned.truncate(obj_len);
        Ok(owned)
    }

    pub(crate) fn bytes(&self, file: &mut RootFileReader, _: Option<&[u8]>) -> Result<Vec<u8>> {
        self.load(file)
    }

    fn load(&self, file: &mut RootFileReader) -> Result<Vec<u8>> {
        let seek_key = u64::try_from(self.seek_key).map_err(|_| {
            riofs::Error::Format(format!("negative key seek_key: {}", self.seek_key))
        })?;
        let key_len = u64::try_from(self.key_len)
            .map_err(|_| riofs::Error::Format(format!("negative key key_len: {}", self.key_len)))?;
        let obj_len = usize::try_from(self.obj_len)
            .map_err(|_| riofs::Error::Format(format!("invalid key obj_len: {}", self.obj_len)))?;
        let start = seek_key
            .checked_add(key_len)
            .ok_or_else(|| riofs::Error::Format("key payload offset overflow".to_string()))?;

        if self.is_compressed() {
            let n_bytes = u64::try_from(self.n_bytes).map_err(|_| {
                riofs::Error::Format(format!("negative key n_bytes: {}", self.n_bytes))
            })?;
            let compressed_len = n_bytes.checked_sub(key_len).ok_or_else(|| {
                riofs::Error::Format(format!(
                    "key n_bytes ({n_bytes}) is smaller than key_len ({key_len})"
                ))
            })?;
            let mut buf = Vec::new();
            buf.try_reserve_exact(obj_len).map_err(|e| {
                riofs::Error::Format(format!(
                    "key obj_len allocation failed for {obj_len} bytes: {e}"
                ))
            })?;
            buf.resize(obj_len, 0);
            let sr = file.read_at(start, compressed_len)?;

            rcompress::decompress(&mut buf, &sr)?;

            return Ok(buf);
        }

        let buf = file.read_at(start, obj_len as u64)?;
        Ok(buf)
    }

    pub(crate) fn object(
        &self,
        file: &mut RootFileReader,
        ctx: Option<&dyn StreamerInfoContext>,
    ) -> riofs::Result<Option<Box<dyn FactoryItemRead>>> {
        // return &self.obj;

        // if let Some(ref obj) = self.obj {
        //     return Ok(Some(obj));
        // }

        let buf = self.bytes(file, None)?;

        let fct = rtypes::FACTORY.get(&self.class)?;

        let v = fct();
        //obj, ok := v.Interface().(root.OBJECT)
        let obj: Box<dyn rtypes::FactoryItemRead> = v;

        // vv, ok := obj.(rbytes.Unmarshaler)
        let mut vv: Box<dyn rtypes::FactoryItemRead> = obj;

        // vv.unmarshal(&mut RBuffer::new(&buf, self.key_len as u32))?;
        vv.unmarshal(&mut RBuffer::new(&buf, self.key_len as u32).with_info_context(ctx))?;

        // self.objarr = *objs.downcast::<rcont::objarray::OBJ_ARRAY>().unwrap();

        let obj = Some(vv);

        Ok(obj)
    }
    pub(crate) fn key_len(&self) -> i32 {
        self.key_len
    }
    pub(crate) fn set_class(&mut self, class: &str) {
        self.class = class.to_string();
    }

    pub(crate) fn cycle(&self) -> i32 {
        self.cycle as i32
    }
    pub fn n_bytes(&self) -> i32 {
        self.n_bytes
    }
    pub fn seek_key(&self) -> i64 {
        self.seek_key
    }
    pub fn buffer(&self) -> &Vec<u8> {
        &self.buffer
    }

    pub(crate) fn write_to_file(&self, w: &mut RootFileWriter) -> Result<()> {
        if self.left > 0 {
            return Err(riofs::Error::Format(format!(
                "KEY::write_to_file: left > 0 ({})",
                self.left
            )));
        }

        let mut buf = WBuffer::new(0);
        self.marshal(&mut buf)?;

        let buf = buf.buffer();
        trace!(";KEY.write_to_file.buf.value:{:?}", buf);
        trace!(";KEY.write_to_file.buf.value:{:x?}", buf);
        trace!(";KEY.write_to_file.buf.wstart:{:?}", self.seek_key);

        w.write_at(&buf, self.seek_key as u64)?;
        let buf = self.buffer();
        trace!(";KEY.write_to_file.k.buf.value:{:?}", buf);
        trace!(";KEY.write_to_file.k.buf.value:{:x?}", buf);
        trace!(
            ";KEY.write_to_file.k.buf.wstart:{:?}",
            self.seek_key as u64 + self.key_len as u64
        );
        w.write_at(buf, self.seek_key as u64 + self.key_len as u64)?;

        Ok(())
    }
    pub(crate) fn rvers(&self) -> i16 {
        self.rvers
    }
    pub fn class_name(&self) -> &str {
        &self.class
    }
    pub fn set_cycle(&mut self, cycle: i16) {
        self.cycle = cycle;
    }
    pub(crate) fn estimated_key_len(name: &str, title: &str, class: &str, is_big: bool) -> i32 {
        key_len_for(name, title, class, is_big)
    }
}

fn key_len_for(name: &str, title: &str, class: &str, is_big: bool) -> i32 {
    let mut nbytes = 22;

    if is_big {
        nbytes += 8;
    }

    nbytes += datime_sizeof();

    nbytes += tstring_sizeof(class);
    nbytes += tstring_sizeof(name);
    nbytes += tstring_sizeof(title);

    if class == "TBasket" {
        nbytes += 2; // version
        nbytes += 4; // bufsize
        nbytes += 4; // nevsize
        nbytes += 4; // nevbuf
        nbytes += 4; // last
        nbytes += 1; // flag
    }

    nbytes
}

#[cfg(test)]
mod tests {
    use super::Key;
    use crate::rbytes::rbuffer::RBuffer;
    use crate::rbytes::wbuffer::WBuffer;
    use crate::rbytes::{Marshaler, Unmarshaler};

    /// A KEY with a negative n_bytes (GAP marker) must fail to marshal with
    /// an Err instead of panicking.
    #[test]
    fn key_marshal_negative_n_bytes_returns_error() {
        let key = Key {
            n_bytes: -1,
            ..Default::default()
        };

        let mut w = WBuffer::new(0);
        let err = key.marshal(&mut w).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Format(_)),
            "got {err:?}"
        );
    }

    /// Unmarshaling a truncated KEY buffer must return an Err (the RBuffer
    /// length check) instead of panicking on out-of-range slice indexing.
    /// n_bytes = 6 forces the parse past rvers/obj_len into the 4-byte
    /// datetime field, which is truncated.
    #[test]
    fn key_unmarshal_truncated_returns_error() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&6i32.to_be_bytes()); // n_bytes = 6
        buf.extend_from_slice(&[0_u8; 4]); // rvers(2) + obj_len(2 of 4) bytes
        let mut key = Key::default();
        let mut r = RBuffer::new(&buf, 0);
        let err = key.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Format(_)),
            "got {err:?}"
        );
    }

    /// Regression test for the `fuzz_open_and_iterate` crash (`capacity overflow`):
    /// forged negative `obj_len`, `seek_key`, `key_len`, or compressed
    /// `n_bytes < key_len` must return `Err(Error::Format)` instead of panicking.
    #[test]
    fn key_load_rejects_negative_and_underflowing_bounds() {
        let mut reader = crate::riofs::file::RootFileReader::from_bytes(vec![0u8; 64]);

        let cases = [
            Key {
                obj_len: -1,
                key_len: 16,
                n_bytes: 32,
                ..Default::default()
            },
            Key {
                seek_key: -8,
                obj_len: 8,
                key_len: 16,
                n_bytes: 24,
                ..Default::default()
            },
            Key {
                obj_len: 8,
                key_len: -4,
                n_bytes: 24,
                ..Default::default()
            },
            // Compressed (`obj_len != n_bytes - key_len`) with `n_bytes < key_len`
            Key {
                obj_len: 32,
                key_len: 40,
                n_bytes: 16,
                ..Default::default()
            },
        ];

        for key in cases {
            let err = key.bytes(&mut reader, None).unwrap_err();
            assert!(
                matches!(err, crate::riofs::Error::Format(_)),
                "expected Format error for {key:?}, got {err:?}"
            );
        }
    }

    /// `RootFileReader::read_at_into` must fail cleanly via `try_reserve` on an
    /// unallocatable length instead of panicking with `capacity overflow`.
    #[test]
    fn read_at_into_rejects_unallocatable_length() {
        let reader = crate::riofs::file::RootFileReader::from_bytes(vec![0u8; 16]);
        let mut dst = Vec::new();
        let err = reader.read_at_into(0, usize::MAX, &mut dst).unwrap_err();
        assert!(
            matches!(err, crate::riofs::Error::Format(_)),
            "expected Format error, got {err:?}"
        );
    }
}
