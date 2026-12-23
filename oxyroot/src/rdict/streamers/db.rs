use crate::rdict::StreamerInfo;
use crate::rdict::error::Result;
use crate::rdict::streamers::streamers_db_generated::populate_db;
use crate::riofs::dir::TDirectoryFile;
use crate::root::traits::Named;
use crate::rtypes::factory::FactoryItemWrite;
use log::trace;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::AtomicUsize;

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

    #[cfg_attr(
        not(test),
        expect(
            clippy::expect_used,
            reason = "built-in generated streamer DB initialization is infallible"
        )
    )]
    populate_db(&mut db).expect("built-in streamer DB must be valid");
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
        .ok_or_else(|| crate::rdict::error::Error::StreamerClassNotFound(typename.to_string()))?;

    trace!(";streamer_info_from.si: {:?}", si);

    Ok(si)
}

pub(crate) fn streamer_info(name: &str, vers: i16) -> Result<StreamerInfo> {
    // Lot H5: delegate to the non-panicking lookup so a class absent from
    // the generated streamer database returns Err(CanNotFoundClass) instead
    // of hitting `.unwrap()` on `None`.
    try_streamer_info(name, vers)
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
        None => Err(crate::rdict::error::Error::StreamerClassNotFound(
            name.to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lot H5: `streamer_info` used to hit `.unwrap()` on `None` for a class
    /// absent from the generated streamer database: it must now return
    /// `Err(Error::CanNotFoundClass)` without panicking.
    #[test]
    fn streamer_info_unknown_class_returns_error() {
        let err = streamer_info("NonExistentClass_H5", -1).unwrap_err();
        assert!(
            matches!(err, crate::rdict::error::Error::StreamerClassNotFound(ref name) if name == "NonExistentClass_H5"),
            "expected CanNotFoundClass(\"NonExistentClass_H5\"), got {err:?}"
        );

        // `try_streamer_info` keeps the same non-panicking behavior.
        let err = try_streamer_info("NonExistentClass_H5", -1).unwrap_err();
        assert!(
            matches!(err, crate::rdict::error::Error::StreamerClassNotFound(_)),
            "expected CanNotFoundClass, got {err:?}"
        );
    }
}
