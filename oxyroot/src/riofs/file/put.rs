use log::trace;

use crate::error::KeyClassMismatchError;
use crate::rdict::StreamerInfo;
use crate::rdict::streamers::db::streamer_info_from;
use crate::riofs::file::paths::split_object_path;
use crate::riofs::file::root::RootFile;
use crate::riofs::key::Key;
use crate::riofs::{Error, Result};
use crate::root::traits::Named;
use crate::rtypes::factory::FactoryItemWrite;
use crate::utils::is_core_type;

impl RootFile {
    pub(crate) fn put_object<T>(&mut self, name: &str, obj: &T) -> Result<()>
    where
        T: FactoryItemWrite,
    {
        if name.is_empty() {
            return self.put_object_in_dir(&[], "", obj);
        }
        let (dir_segments, leaf_name) = split_object_path(name)?;
        self.put_object_in_dir(&dir_segments, leaf_name, obj)
    }

    pub(crate) fn put_object_in_dir<T>(
        &mut self,
        dir_path: &[String],
        name: &str,
        obj: &T,
    ) -> Result<()>
    where
        T: FactoryItemWrite,
    {
        trace!(";TDirectoryFile.put.name:{:?}", name);
        let seek_pdir = self.ensure_dir_path(dir_path)?;

        let name = if name.is_empty() { obj.name() } else { name };
        let title = obj.title();

        trace!(";TDirectoryFile.put.name:{:?}", name);
        trace!(";TDirectoryFile.put.title:{:?}", title);

        let mut cycle = 0;

        {
            let target_dir = self.dir_at(dir_path)?;
            for key in target_dir.keys().iter() {
                if key.name() != name {
                    continue;
                }
                if key.class_name() != obj.class() {
                    return Err(Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
                        key: key.name().to_string(),
                        key_class: key.class_name().to_string(),
                        obj_class: obj.class().to_string(),
                    })));
                }

                if key.cycle() > cycle {
                    cycle = key.cycle();
                }
            }
        }

        cycle += 1;
        let typename = obj.class();
        trace!(";TDirectoryFile.put.typename:{:?}", typename);
        trace!(
            ";TDirectoryFile.put.is_core_type:{:?}",
            is_core_type(typename)
        );

        if !is_core_type(typename) {
            let _cxx = typename;
            let streamer = streamer_info_from(obj, &mut self.dir)?;
            self.add_streamer_info(streamer);
        }

        let mut key = Key::new_from_object_in_dir(name, title, obj.class(), obj, self, seek_pdir)?;
        key.set_cycle(cycle as i16);
        key.write_to_file(self.writer()?)?;
        self.dir_at_mut(dir_path)?.keys.push(key);
        Ok(())
    }

    pub(crate) fn add_streamer_info(&mut self, si: StreamerInfo) {
        if self.sinfos.list().iter().any(|s| s.name() == si.name()) {
            return;
        }

        self.sinfos.push(si);
        trace!(
            ";TDirectoryFile.put.file.sinfos.len:{:?}",
            self.sinfos.list.len()
        );
    }
}
