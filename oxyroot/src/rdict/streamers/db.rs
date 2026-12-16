use crate::rdict::error::Result;
use crate::rdict::streamers::streamers_db_generated::populate_db;
use crate::rdict::StreamerInfo;
use crate::riofs::dir::TDirectoryFile;
use crate::root::traits::Named;
use crate::rtypes::factory::FactoryItemWrite;
use log::trace;
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::LazyLock;

#[derive(Debug)]
pub struct DbStreamer {
    map: HashMap<String, StreamerInfo>,
}

impl DbStreamer {
    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
        }
    }

    pub fn insert(&mut self, streamer_info: StreamerInfo) {
        let key = format!("{}-{}", streamer_info.name(), streamer_info.clsver());
        self.map.insert(key, streamer_info);
    }

    pub fn get(&self, key: &str, vers: i16) -> Option<StreamerInfo> {
        let ret = if vers > 0 {
            let key = format!("{}-{}", key, vers);
            self.map.get(&key).cloned()
        } else {
            let start = format!("{}-", key);
            match DBSTREAMER.keys().find(|k| k.starts_with(&start)) {
                Some(k) => self.map.get(k).cloned(),
                None => None,
            }
        };
        match ret {
            None => None,
            Some(mut si) => {
                si.id = ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Some(si)
            }
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.map.keys()
    }
}

pub static DBSTREAMER: LazyLock<DbStreamer> = LazyLock::new(|| {
    let mut db = DbStreamer::new();

    populate_db(&mut db).unwrap();
    crate::rhist::streamers::populate_hist_streamers(&mut db);

    db
});

pub static ID: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn streamer_info_from<T>(obj: &T, _dir: &mut TDirectoryFile) -> Result<StreamerInfo>
where
    T: FactoryItemWrite,
{
    let typename = obj.class();
    let _cxxtype = obj.class();
    let _vers = -1;

    let vers = T::rversion(obj);

    trace!(";streamer_info_from.typename: {}", typename);
    trace!(";streamer_info_from.vers: {}", vers);

    let si = DBSTREAMER
        .get(typename, vers)
        .unwrap_or_else(|| panic!("can not extract streamer for '{}'", typename));

    trace!(";streamer_info_from.si: {:?}", si);

    Ok(si)
}

pub(crate) fn streamer_info(name: &str, vers: i16) -> Result<StreamerInfo> {
    // trace!(";streamer_info.name: {:?}", name);

    let si = DBSTREAMER.get(name, vers).unwrap();

    // trace!(";streamer_info.si: {:?}", si);

    Ok(si)
}

/// Like [`streamer_info`] but returning `Err(Error::CanNotFoundClass)`
/// instead of panicking when the class is absent from the generated streamer
/// database.
///
/// Lot 6a: `TStreamerObjectAny` elements reference nested classes that may be
/// user-defined (and absent from the generated database); the deep-streamer
/// resolution in `RootFile::find_deep_streamer` uses this non-panicking
/// lookup so an unknown nested class degrades gracefully instead of aborting
/// the file write.
pub(crate) fn try_streamer_info(name: &str, vers: i16) -> Result<StreamerInfo> {
    match DBSTREAMER.get(name, vers) {
        Some(si) => Ok(si),
        None => Err(crate::rdict::error::Error::CanNotFoundClass(
            name.to_string(),
        )),
    }
}
