use crate::riofs::file::{RootFile, RootFileReader};

use crate::rbase::named::Named as ObjNamed;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::{Marshaler, StreamerInfoContext, Unmarshaler};
use crate::riofs::key::Key;
use crate::riofs::utils::{datetime_to_u32, decode_name_cycle};
use crate::root::traits::Named;
use crate::root::traits::Object;

use crate::error::{KeyClassMismatchError, KeyNotFoundError};
use crate::rbytes::wbuffer::WBuffer;
use crate::riofs::{Error, Result, utils};
use crate::root::traits;
use chrono::{DateTime, Utc};
use log::trace;
use uuid::Uuid;

use crate::rtypes::FactoryItemRead;
use crate::rvers;

#[derive(Clone)]
pub(crate) struct TDirectory {
    pub(crate) rvers: i16,
    _uuid: Uuid,
    named: ObjNamed,
}

impl Default for TDirectory {
    fn default() -> Self {
        TDirectory {
            rvers: rvers::DIRECTORY,
            _uuid: Uuid::default(),
            named: ObjNamed::default(),
        }
    }
}

impl TDirectory {
    pub fn named(&self) -> &ObjNamed {
        &self.named
    }
}

#[derive(Clone)]
pub(crate) struct TDirectoryFile {
    ctime: DateTime<Utc>,
    mtime: DateTime<Utc>, //
    n_bytes_keys: i32,
    pub(crate) n_bytes_name: i32,
    // seekdir: i64,
    // seekparent: i64,
    // seekkeys: i64,
    dir: TDirectory,
    pub seek_dir: i64,
    pub seek_parent: i64,
    pub(crate) seek_keys: i64,
    class_name: String,
    pub(crate) keys: Vec<Key>,
    pub(crate) subdirs: Vec<TDirectoryFile>,
}

impl Default for TDirectoryFile {
    fn default() -> Self {
        TDirectoryFile {
            ctime: utils::now(),
            mtime: utils::now(),
            n_bytes_keys: 0,
            n_bytes_name: 0,
            dir: TDirectory::default(),
            seek_dir: 0,
            seek_parent: 0,
            seek_keys: 0,
            class_name: String::new(),
            keys: Vec::new(),
            subdirs: Vec::new(),
        }
    }
}

impl traits::Object for TDirectoryFile {
    fn class(&self) -> &'_ str {
        "TDirectoryFile"
    }
}

impl TDirectoryFile {
    pub(crate) fn new(name: String) -> Self {
        let mut dir = TDirectoryFile::default();
        dir.dir.named.name = name;
        dir
    }

    pub(crate) fn set_title(&mut self, title: String) {
        self.dir.named.title = title;
    }

    pub fn read_keys(&mut self, file: &mut RootFile) -> Result<()> {
        let mut reader = file.reader_mut_clone()?;
        self.read_keys_with_reader(&mut reader)
    }

    pub(crate) fn read_keys_with_reader(&mut self, reader: &mut RootFileReader) -> Result<()> {
        if self.seek_keys == 0 {
            return Ok(());
        }
        if self.seek_keys < 0 {
            return Err(Error::Format(format!(
                "directory has negative seek_keys {}",
                self.seek_keys
            )));
        }

        let data = reader.read_at(self.seek_keys as u64, self.n_bytes_keys as u64)?;
        trace!("read_keys data = {:?}", data);

        let mut r = RBuffer::new(&data, 0);

        let hdr = r.read_object_into::<Key>()?;

        trace!("read_keys: hdr = {:?}", hdr);

        let data = reader.read_at(
            self.seek_keys as u64 + hdr.key_len() as u64,
            hdr.obj_len() as u64,
        )?;

        let mut r = RBuffer::new(&data, 0);
        let nkeys = r.read_i32()?;

        trace!("read_keys: nkeys = {:?}", nkeys);

        for i in 0..nkeys {
            trace!("read_keys: i = {:?}", i);
            let mut k = r.read_object_into::<Key>()?;
            trace!("read_keys: k = {:?}", k);
            if k.class() == "TDirectory" {
                k.set_class("TDirectoryFile");
            }

            self.keys.push(k);
        }

        Ok(())
    }

    pub(crate) fn ensure_subdir_loaded(
        &mut self,
        name: &str,
        reader: &mut RootFileReader,
    ) -> Result<&mut TDirectoryFile> {
        if let Some(pos) = self.subdirs.iter().position(|d| d.dir.named.name == name) {
            return Ok(&mut self.subdirs[pos]);
        }

        let key = self
            .keys
            .iter()
            .filter(|k| k.name() == name)
            .max_by_key(|k| k.cycle())
            .ok_or_else(|| {
                Error::KeyNotFound(Box::new(KeyNotFoundError {
                    key: name.to_string(),
                    file: reader.to_string(),
                }))
            })?;

        if key.class() != "TDirectoryFile" {
            return Err(Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
                key: name.to_string(),
                key_class: key.class().to_string(),
                obj_class: "TDirectoryFile".to_string(),
            })));
        }

        let bytes = key.bytes(reader, None)?;
        let mut subdir = TDirectoryFile::default();
        subdir.unmarshal(&mut RBuffer::new(&bytes, key.key_len() as u32))?;
        subdir.dir.named.name = key.name().to_string();
        subdir.dir.named.title = key.title().to_string();
        subdir.read_keys_with_reader(reader)?;
        self.subdirs.push(subdir);
        let idx = self.subdirs.len() - 1;
        Ok(&mut self.subdirs[idx])
    }

    pub fn read_dir_info(file: &mut RootFile) -> Result<TDirectoryFile> {
        let nbytesname = file.n_bytes_name() as i64;
        let nbytes = nbytesname as u64 + TDirectoryFile::record_size(file.version()) as u64;
        let min_dir_record = if file.version() >= 40000 {
            42u64
        } else {
            30u64
        };
        let begin = file.begin() as u64;

        trace!(
            "have to read nbytes = {} from {} to {}",
            nbytes,
            begin,
            begin + nbytes
        );

        if (nbytesname as u64 + min_dir_record + begin) > (file.end() as u64) {
            return Err(Error::Format(
                "file has an incorrect header length".to_string(),
            ));
        }

        let read_len = nbytes.min((file.end() as u64) - begin);
        let data = file.read_at(begin, read_len)?;
        let nbytesname = nbytesname as usize;

        let mut r = RBuffer::new(&data[nbytesname..], 0);
        let mut dir = r.read_object_into::<TDirectoryFile>()?;
        // r.read_object(&mut file.dir);

        let mut nk = 4; // KEY::fNumberOfBytes
        let mut r = RBuffer::new(&data[nk..], 0);
        let key_version = r.read_i16()?;

        if key_version > 1000 {
            // large files
            nk += 2; // KEY::fVersion
            nk += 2 * 4; // KEY::fObjectSize, Date
            nk += 2 * 2; // KEY::fKeyLength, fCycle
            nk += 2 * 8; // KEY::fSeekKey, fSeekParentDirectory
        } else {
            nk += 2; // KEY::fVersion
            nk += 2 * 4; // KEY::fObjectSize, Date
            nk += 2 * 2; // KEY::fKeyLength, fCycle
            nk += 2 * 4; // KEY::fSeekKey, fSeekParentDirectory
        }

        let mut r = RBuffer::new(&data[nk..], 0);
        dir.class_name = r.read_string()?.to_string();
        dir.dir.named.name = r.read_string()?.to_string();
        dir.dir.named.title = r.read_string()?.to_string();

        if dir.n_bytes_name < 10 || dir.n_bytes_name > 1000 {
            return Err(Error::Format(format!(
                "cannot read directory info: n_bytes_name {} out of allowed range [10, 1000]",
                dir.n_bytes_name
            )));
        }

        Ok(dir)
    }

    pub(crate) fn close(&mut self, file: &mut RootFile) -> Result<()> {
        trace!(";TDirectoryFile.close:{:?}", true);
        self.save(file)?;
        Ok(())
    }

    fn save(&mut self, file: &mut RootFile) -> Result<()> {
        let mut subdirs = std::mem::take(&mut self.subdirs);
        for sub in &mut subdirs {
            if let Err(e) = sub.save(file) {
                self.subdirs = subdirs;
                return Err(e);
            }
        }
        self.subdirs = subdirs;

        self.save_keys(file)?;
        self.write_header(file)?;

        Ok(())
    }

    fn save_keys(&mut self, file: &mut RootFile) -> Result<()> {
        trace!(";TDirectoryFile.save_keys:{:?}", true);
        trace!(
            ";TDirectoryFile.save_keys.n_bytes_keys:{:?}",
            self.n_bytes_keys
        );
        trace!(";TDirectoryFile.save_keys.keys.len:{:?}", self.keys.len());

        let mut n_bytes = 4;

        for (i, key) in self.keys.iter().enumerate() {
            trace!(
                ";TDirectoryFile.save_keys.for_loop.0.{i}.name:{:?}",
                key.name()
            );
            trace!(
                ";TDirectoryFile.save_keys.for_loop.0.{i}.key_len:{:?}",
                key.key_len()
            );
            n_bytes += key.key_len();
        }

        let mut hdr = Key::new_in_dir(
            self.dir().named().name.clone(),
            self.dir().named().title.clone(),
            "TDirectory".to_string(),
            n_bytes,
            file,
            self.seek_dir,
        )?;

        let mut buf = WBuffer::new(0);
        buf.write_i32(self.keys.len() as i32)?;

        for (i, key) in self.keys.iter().enumerate() {
            trace!(
                ";TDirectoryFile.save_keys.for_loop.1.{i}.name:{:?}",
                key.name()
            );
            trace!(
                ";TDirectoryFile.save_keys.for_loop.1.{i}.pos_before_marshal:{:?}",
                buf.pos()
            );
            key.marshal(&mut buf)?;
            trace!(
                ";TDirectoryFile.save_keys.for_loop.1.{i}.pos_after_marshal:{:?}",
                buf.pos()
            );
        }
        let raw = buf.buffer();
        if raw.len() != n_bytes as usize {
            return Err(Error::Format(format!(
                "TDirectoryFile::save_keys buffer length mismatch: marshalled {} bytes, expected {}",
                raw.len(),
                n_bytes
            )));
        }
        hdr.set_buffer(raw, false);

        self.seek_keys = hdr.seek_key();
        trace!(";TDirectoryFile.save_keys.seek_keys:{:?}", self.seek_keys);
        self.n_bytes_keys = hdr.n_bytes();
        trace!(
            ";TDirectoryFile.save_keys.n_bytes_keys:{:?}",
            self.n_bytes_keys
        );

        hdr.write_to_file(file.writer()?)?;
        trace!(";TDirectoryFile.save_keys.f.end:{:?}", file.end());

        Ok(())
    }

    fn write_header(&mut self, file: &mut RootFile) -> Result<()> {
        self.mtime = utils::now();
        let threshold = file.big_file_threshold();
        if file.is_big_file()
            || self.seek_dir > threshold
            || self.seek_parent > threshold
            || self.seek_keys > threshold
        {
            self.promote_to_big_file();
        }

        let n_bytes = Self::record_size(file.version()) as i32;
        trace!(";TDirectoryFile.write_header.n_bytes:{:?}", n_bytes);
        trace!(
            ";TDirectoryFile.write_header.file.version:{:?}",
            file.version()
        );

        let mut buf = WBuffer::new(0);
        self.marshal(&mut buf)?;

        let buf = buf.buffer();
        trace!(";TDirectoryFile.write_header.buf.len:{:?}", buf.len());
        trace!(";TDirectoryFile.write_header.buf.value:{:?}", buf);
        let wstart = self.seek_dir as u64 + self.n_bytes_name as u64;
        trace!(";TDirectoryFile.write_header.buf.wstart:{:?}", wstart);

        file.write_at(&buf, wstart)?;

        Ok(())
    }

    pub(crate) fn get_object(
        &self,
        namecycle: &str,
        file: &mut RootFileReader,
        ctx: Option<&dyn StreamerInfoContext>,
    ) -> Result<Box<dyn FactoryItemRead>> {
        trace!("get_object, namecycle = {}", namecycle);

        let (name, cycle) = decode_name_cycle(namecycle)?;
        trace!("get_object, name = {}", name);
        trace!("self.keys.len = {}", self.keys.len());

        let mut keys = self
            .keys
            .iter()
            .filter(|k| k.name() == name && (cycle == 9999 || k.cycle() == i32::from(cycle)))
            .collect::<Vec<_>>();

        let key = match keys.len() {
            0 => {
                return Err(Error::KeyNotFound(Box::new(KeyNotFoundError {
                    key: name.to_string(),
                    file: file.to_string(),
                })));
            }
            1 => keys.remove(0),
            _ => {
                keys.sort_by_key(|k| k.cycle());
                keys[keys.len() - 1]

                // unimplemented!()
            }
        };

        let obj = key.object(file, ctx)?;

        match obj {
            None => Err(Error::KeyNotFound(Box::new(KeyNotFoundError {
                key: namecycle.to_string(),
                file: String::new(),
            }))),
            Some(o) => Ok(o),
        }
    }

    pub fn record_size(version: i32) -> i64 {
        let mut nbytes: i64 = 0;
        nbytes += 2; // fVersion
        nbytes += 4; // ctime
        nbytes += 4; // mtime
        nbytes += 4; // nbyteskeys
        nbytes += 4; // nbytesname
        if version >= 40000 {
            // assume that the file may be above 2 Gbytes if file version is > 4
            nbytes += 8; // seekdir
            nbytes += 8; // seekparent
            nbytes += 8; // seekkeys
        } else {
            nbytes += 4; // seekdir
            nbytes += 4; // seekparent
            nbytes += 4; // seekkeys
        }

        let uuid_size = 18;

        nbytes += uuid_size;

        nbytes
    }
    pub(crate) fn keys(&self) -> &Vec<Key> {
        &self.keys
    }
    pub fn dir(&self) -> &TDirectory {
        &self.dir
    }
    pub(crate) fn is_big_file(&self) -> bool {
        self.dir.rvers > 1000
    }
    pub(crate) fn promote_to_big_file(&mut self) {
        if self.dir.rvers <= 1000 {
            self.dir.rvers += 1000;
        }
    }
}

impl Unmarshaler for TDirectoryFile {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let version = r.read_i16()?;
        trace!("version: {}", version);

        let ctime = r.read_u32()?;
        let mtime = r.read_u32()?;

        // A corrupt (out-of-range) timestamp must return an error instead of
        // panicking on `unwrap()`.
        let ctime = DateTime::from_timestamp(ctime as i64, 0).ok_or_else(|| {
            Error::Format(format!(
                "TDirectoryFile::unmarshal: invalid ctime timestamp {}",
                ctime as i64
            ))
        })?;
        let mtime = DateTime::from_timestamp(mtime as i64, 0).ok_or_else(|| {
            Error::Format(format!(
                "TDirectoryFile::unmarshal: invalid mtime timestamp {}",
                mtime as i64
            ))
        })?;
        trace!("read ctime = {}", ctime);

        let n_bytes_keys = r.read_i32()?;
        let n_bytes_name = r.read_i32()?;

        let is_big_file = version > 1000;

        let seek_dir = if is_big_file {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };
        let seek_parent = if is_big_file {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };
        let seek_keys = if is_big_file {
            r.read_i64()?
        } else {
            r.read_i32()? as i64
        };

        let uuid = if version % 1000 >= 2 {
            let _ = r.read_u16()?;
            let mut uuid: [u8; 16] = [0; 16];
            // r.read(&mut uuid)?;
            r.read_array_u8_into(&mut uuid)?;
            Uuid::from_bytes(uuid)
        } else {
            Uuid::nil()
        };

        self.ctime = ctime;
        self.mtime = mtime;
        self.n_bytes_keys = n_bytes_keys;
        self.n_bytes_name = n_bytes_name;
        self.seek_dir = seek_dir;
        self.seek_parent = seek_parent;
        self.seek_keys = seek_keys;
        self.dir = TDirectory {
            _uuid: uuid,
            rvers: version,
            ..Default::default()
        };

        Ok(())
    }
}

impl Marshaler for TDirectoryFile {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let beg = w.pos();
        let version = self.dir().rvers;
        trace!(";TDirectoryFile.marshal.beg:{:?}", beg);
        trace!(";TDirectoryFile.marshal.version:{:?}", version);
        w.write_i16(version)?;

        trace!(";TDirectoryFile.marshal.ctime.date:{:?}", self.ctime);
        let t = datetime_to_u32(self.ctime);
        trace!(";TDirectoryFile.marshal.ctime.u32:{:?}", t);
        w.write_u32(t)?;
        w.write_u32(datetime_to_u32(self.mtime))?;
        trace!(
            ";TDirectoryFile.marshal.n_bytes_keys:{:?}",
            self.n_bytes_keys
        );
        w.write_i32(self.n_bytes_keys)?;
        trace!(
            ";TDirectoryFile.marshal.n_bytes_name:{:?}",
            self.n_bytes_name
        );
        w.write_i32(self.n_bytes_name)?;

        if self.is_big_file() {
            w.write_i64(self.seek_dir)?;
            w.write_i64(self.seek_parent)?;
            w.write_i64(self.seek_keys)?;
        } else {
            w.write_i32(self.seek_dir as i32)?;
            w.write_i32(self.seek_parent as i32)?;
            w.write_i32(self.seek_keys as i32)?;
        }

        trace!(";TDirectoryFile.marshal.seek_dir:{:?}", self.seek_dir);
        trace!(";TDirectoryFile.marshal.seek_parent:{:?}", self.seek_parent);
        trace!(";TDirectoryFile.marshal.seek_keys:{:?}", self.seek_keys);

        // Write the ROOT TUUID class version.
        w.write_i16(rvers::UUID)?;

        w.write_array_u8(self.dir._uuid.as_ref())?;
        if !self.is_big_file() {
            for _ in 0..3 {
                w.write_i32(0)?;
            }
        }
        let end = w.pos();
        trace!(";TDirectoryFile.marshal.end:{:?}", end);
        Ok(end - beg)
    }
}

#[cfg(test)]
mod tests {
    use super::TDirectoryFile;
    use crate::rbytes::Unmarshaler;
    use crate::rbytes::rbuffer::RBuffer;
    use uuid::Uuid;

    #[test]
    fn tdirectory_v1_big_file_without_uuid_unmarshal() {
        // 42-byte TDirectory v1 (1001) record as written by Geant4 tools::wroot::directory
        let mut buf = Vec::new();
        buf.extend_from_slice(&1001i16.to_be_bytes()); // version = 1 + 1000
        buf.extend_from_slice(&1_700_000_000u32.to_be_bytes()); // ctime
        buf.extend_from_slice(&1_700_000_001u32.to_be_bytes()); // mtime
        buf.extend_from_slice(&120i32.to_be_bytes()); // n_bytes_keys
        buf.extend_from_slice(&50i32.to_be_bytes()); // n_bytes_name
        buf.extend_from_slice(&100i64.to_be_bytes()); // seek_dir
        buf.extend_from_slice(&64i64.to_be_bytes()); // seek_parent
        buf.extend_from_slice(&200i64.to_be_bytes()); // seek_keys
        assert_eq!(buf.len(), 42);

        let mut dir = TDirectoryFile::default();
        let mut r = RBuffer::new(&buf, 0);
        dir.unmarshal(&mut r).unwrap();
        assert_eq!(r.len(), 0);
        assert_eq!(dir.dir().rvers, 1001);
        assert_eq!(dir.n_bytes_name, 50);
        assert_eq!(dir.seek_dir, 100);
        assert_eq!(dir.seek_parent, 64);
        assert_eq!(dir.seek_keys, 200);
        assert_eq!(dir.dir()._uuid, Uuid::nil());
    }

    #[test]
    fn tdirectory_v1_small_file_without_uuid_unmarshal() {
        // 30-byte TDirectory v1 (small file, 32-bit seeks, no UUID)
        let mut buf = Vec::new();
        buf.extend_from_slice(&1i16.to_be_bytes()); // version = 1
        buf.extend_from_slice(&1_700_000_000u32.to_be_bytes()); // ctime
        buf.extend_from_slice(&1_700_000_001u32.to_be_bytes()); // mtime
        buf.extend_from_slice(&88i32.to_be_bytes()); // n_bytes_keys
        buf.extend_from_slice(&44i32.to_be_bytes()); // n_bytes_name
        buf.extend_from_slice(&128i32.to_be_bytes()); // seek_dir
        buf.extend_from_slice(&64i32.to_be_bytes()); // seek_parent
        buf.extend_from_slice(&256i32.to_be_bytes()); // seek_keys
        assert_eq!(buf.len(), 30);

        let mut dir = TDirectoryFile::default();
        let mut r = RBuffer::new(&buf, 0);
        dir.unmarshal(&mut r).unwrap();
        assert_eq!(r.len(), 0);
        assert_eq!(dir.dir().rvers, 1);
        assert_eq!(dir.seek_dir, 128);
        assert_eq!(dir.seek_parent, 64);
        assert_eq!(dir.seek_keys, 256);
        assert_eq!(dir.dir()._uuid, Uuid::nil());
    }

    #[test]
    fn tdirectory_v5_truncated_missing_uuid_returns_error() {
        // v5 (1005) expects 18 bytes of TUUID after seek_keys and must reject truncated input
        let mut buf = Vec::new();
        buf.extend_from_slice(&1005i16.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&0i32.to_be_bytes());
        buf.extend_from_slice(&0i32.to_be_bytes());
        buf.extend_from_slice(&100i64.to_be_bytes());
        buf.extend_from_slice(&64i64.to_be_bytes());
        buf.extend_from_slice(&200i64.to_be_bytes());

        let mut dir = TDirectoryFile::default();
        let mut r = RBuffer::new(&buf, 0);
        assert!(dir.unmarshal(&mut r).is_err());
    }
}
