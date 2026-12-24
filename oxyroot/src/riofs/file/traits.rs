use crate::error::KeyClassMismatchError;
use crate::rdict::streamers::db::try_streamer_info;
use crate::riofs::Error;
use crate::riofs::file::root::RootFile;
use crate::rtree::tree::reader::ReaderTree;
use crate::rtypes::FactoryItemRead;
use crate::rvers;

mod sealed {
    pub trait Sealed {}
}

/// Marker/dispatch trait for ROOT object types that can be read from a
/// [`RootFile`] via [`RootFile::get`].
pub trait ReadableObject: Sized + sealed::Sealed {
    #[doc(hidden)]
    fn read_from_file(file: &mut RootFile, name: &str) -> crate::Result<Self>;
    #[doc(hidden)]
    fn read_from_file_in_dir(
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<Self>;
}

/// Marker/dispatch trait for ROOT object types that can be written to a
/// [`RootFile`] via [`RootFile::put`].
pub trait WritableObject: sealed::Sealed {
    #[doc(hidden)]
    fn write_to_file(&self, file: &mut RootFile, name: &str) -> crate::Result<()>;
    #[doc(hidden)]
    fn write_to_file_in_dir(
        &self,
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<()>;
}

impl sealed::Sealed for ReaderTree {}

impl ReadableObject for ReaderTree {
    fn read_from_file(file: &mut RootFile, name: &str) -> crate::Result<Self> {
        let objet = file.get_object(name)?;
        Self::from_boxed(file, name, objet)
    }

    fn read_from_file_in_dir(
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<Self> {
        let objet = file.get_object_in_dir(dir_path, name)?;
        Self::from_boxed(file, name, objet)
    }
}

impl ReaderTree {
    fn from_boxed(
        file: &RootFile,
        name: &str,
        objet: Box<dyn FactoryItemRead>,
    ) -> crate::Result<Self> {
        let actual_class = objet.class().to_string();
        let mut objet: ReaderTree = *objet.downcast::<ReaderTree>().map_err(|_| {
            Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
                key: name.to_string(),
                key_class: actual_class,
                obj_class: "TTree".to_string(),
            }))
        })?;

        objet.set_reader(Some(file.reader()?.clone()));
        objet.set_streamer_info(file.sinfos.clone());
        Ok(objet)
    }
}

impl sealed::Sealed for crate::TH1D {}

impl ReadableObject for crate::TH1D {
    fn read_from_file(file: &mut RootFile, name: &str) -> crate::Result<Self> {
        let objet = file.get_object(name)?;
        Self::from_boxed(name, objet)
    }

    fn read_from_file_in_dir(
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<Self> {
        let objet = file.get_object_in_dir(dir_path, name)?;
        Self::from_boxed(name, objet)
    }
}

impl crate::TH1D {
    fn from_boxed(name: &str, objet: Box<dyn FactoryItemRead>) -> crate::Result<Self> {
        let actual_class = objet.class().to_string();
        let objet = objet.downcast::<crate::TH1D>().map_err(|_| {
            Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
                key: name.to_string(),
                key_class: actual_class,
                obj_class: "TH1D".to_string(),
            }))
        })?;
        Ok(*objet)
    }
}

impl WritableObject for crate::TH1D {
    fn write_to_file(&self, file: &mut RootFile, name: &str) -> crate::Result<()> {
        file.put_object(name, self)?;
        if self.has_labels()
            && let Ok(si) = try_streamer_info("TObjString", rvers::OBJ_STRING)
        {
            file.add_streamer_info(si);
        }
        Ok(())
    }

    fn write_to_file_in_dir(
        &self,
        file: &mut RootFile,
        dir_path: &[String],
        name: &str,
    ) -> crate::Result<()> {
        file.put_object_in_dir(dir_path, name, self)?;
        if self.has_labels()
            && let Ok(si) = try_streamer_info("TObjString", rvers::OBJ_STRING)
        {
            file.add_streamer_info(si);
        }
        Ok(())
    }
}
