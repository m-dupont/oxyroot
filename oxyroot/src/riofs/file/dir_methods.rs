use crate::error::{KeyClassMismatchError, KeyNotFoundError};
use crate::rbytes::Marshaler;
use crate::rbytes::wbuffer::WBuffer;
use crate::riofs::dir::TDirectoryFile;
use crate::riofs::file::io::RootFileInner;
use crate::riofs::file::root::RootFile;
use crate::riofs::key::Key;
use crate::riofs::{Error, Result};
use crate::root::traits::Named;

impl RootFile {
    pub(crate) fn dir_at(&self, segments: &[String]) -> Result<&TDirectoryFile> {
        let mut current = &self.dir;
        for seg in segments {
            current = current
                .subdirs
                .iter()
                .find(|d| d.dir().named().name() == seg)
                .ok_or_else(|| {
                    Error::KeyNotFound(Box::new(KeyNotFoundError {
                        key: seg.clone(),
                        file: self.id.clone(),
                    }))
                })?;
        }
        Ok(current)
    }

    pub(crate) fn dir_at_mut(&mut self, segments: &[String]) -> Result<&mut TDirectoryFile> {
        let file_id = self.id.clone();
        let mut current = &mut self.dir;
        for seg in segments {
            current = current
                .subdirs
                .iter_mut()
                .find(|d| d.dir().named().name() == seg)
                .ok_or_else(|| {
                    Error::KeyNotFound(Box::new(KeyNotFoundError {
                        key: seg.clone(),
                        file: file_id.clone(),
                    }))
                })?;
        }
        Ok(current)
    }

    pub(crate) fn resolve_dir_path(&mut self, segments: &[String]) -> Result<()> {
        if segments.is_empty() {
            return Ok(());
        }
        match &self.inner {
            RootFileInner::Reader(reader) => {
                let mut reader = reader.clone();
                let mut current = &mut self.dir;
                for seg in segments {
                    current = current.ensure_subdir_loaded(seg, &mut reader)?;
                }
                Ok(())
            }
            RootFileInner::Writer(_) => {
                let file_id = self.id.clone();
                let mut current = &self.dir;
                for seg in segments {
                    if let Some(next) = current
                        .subdirs
                        .iter()
                        .find(|d| d.dir().named().name() == seg)
                    {
                        current = next;
                    } else if let Some(k) = current.keys.iter().find(|k| k.name() == seg) {
                        return Err(Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
                            key: seg.clone(),
                            key_class: k.class_name().to_string(),
                            obj_class: "TDirectoryFile".to_string(),
                        })));
                    } else {
                        return Err(Error::KeyNotFound(Box::new(KeyNotFoundError {
                            key: seg.clone(),
                            file: file_id,
                        })));
                    }
                }
                Ok(())
            }
            RootFileInner::None => Err(Error::InvalidFileMode("file is not opened".to_string())),
        }
    }

    pub(crate) fn ensure_dir_path(&mut self, segments: &[String]) -> Result<i64> {
        self.writer()?;
        let mut current_seek = self.dir.seek_dir;

        for i in 0..segments.len() {
            let seg = &segments[i];
            let parent_path = &segments[..i];
            let existing = {
                let parent = self.dir_at(parent_path)?;
                if let Some(sub) = parent
                    .subdirs
                    .iter()
                    .find(|d| d.dir().named().name() == seg)
                {
                    Some(sub.seek_dir)
                } else if let Some(k) = parent.keys.iter().find(|k| k.name() == seg) {
                    return Err(Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
                        key: seg.clone(),
                        key_class: k.class_name().to_string(),
                        obj_class: "TDirectoryFile".to_string(),
                    })));
                } else {
                    None
                }
            };

            if let Some(seek) = existing {
                current_seek = seek;
                continue;
            }

            let obj_len = TDirectoryFile::record_size(self.version()) as i32;
            let mut key = Key::new_in_dir(
                seg.clone(),
                seg.clone(),
                "TDirectoryFile".to_string(),
                obj_len,
                self,
                current_seek,
            )?;

            let mut subdir = TDirectoryFile::new(seg.clone());
            subdir.set_title(seg.clone());
            subdir.n_bytes_name = key.key_len();
            subdir.seek_dir = key.seek_key();
            subdir.seek_parent = current_seek;
            let threshold = self.big_file_threshold();
            if self.is_big_file() || subdir.seek_dir > threshold || subdir.seek_parent > threshold {
                subdir.promote_to_big_file();
            }

            let mut buf = WBuffer::new(0);
            subdir.marshal(&mut buf)?;
            key.set_buffer(buf.buffer(), false);
            key.write_to_file(self.writer()?)?;

            current_seek = subdir.seek_dir;
            let parent = self.dir_at_mut(parent_path)?;
            parent.keys.push(key);
            parent.subdirs.push(subdir);
        }

        Ok(current_seek)
    }
}
