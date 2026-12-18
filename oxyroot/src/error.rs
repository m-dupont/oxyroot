/// Result type alias using [`Error`].
pub type Result<T> = core::result::Result<T, Error>;

/// Unified error type returned by public `oxyroot` APIs.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// Underlying I/O error.
    Io(std::io::Error),
    /// Compression or decompression error (invalid level, unsupported codec, etc.).
    Compression(crate::rcompress::Error),
    /// Requested Rust type does not match the branch's ROOT type.
    TypeMismatch { expected: String, given: String },
    /// Requested branch was not found in the `TTree`.
    BranchNotFound { name: String },
    /// Requested key was not found in the `RootFile`.
    KeyNotFound { key: String, file: String },
    /// Key exists in the file, but its ROOT class does not match the requested type.
    KeyClassMismatch {
        key: String,
        key_class: String,
        obj_class: String,
    },
    /// Invalid operation for the current file mode (read-only, write-only, or closed/unopened).
    InvalidFileMode(String),
    /// Invalid ROOT object or key name (e.g. containing `'/'` or invalid cycle syntax).
    InvalidName(String),
    /// Binary format, streamer metadata, or decoding error.
    Format(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Compression(e) => write!(f, "compression error: {e}"),
            Self::TypeMismatch { expected, given } => {
                write!(f, "type mismatch: expected `{expected}`, got `{given}`")
            }
            Self::BranchNotFound { name } => write!(f, "branch not found: `{name}`"),
            Self::KeyNotFound { key, file } => {
                if file.is_empty() {
                    write!(f, "key `{key}` not found")
                } else {
                    write!(f, "key `{key}` not found in `{file}`")
                }
            }
            Self::KeyClassMismatch {
                key,
                key_class,
                obj_class,
            } => write!(
                f,
                "key `{key}` has class `{key_class}`, cannot read as `{obj_class}`"
            ),
            Self::InvalidFileMode(msg) => write!(f, "invalid file mode: {msg}"),
            Self::InvalidName(msg) => write!(f, "invalid name: {msg}"),
            Self::Format(msg) => write!(f, "ROOT format error: {msg}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Compression(e) => Some(e),
            Self::TypeMismatch { .. }
            | Self::BranchNotFound { .. }
            | Self::KeyNotFound { .. }
            | Self::KeyClassMismatch { .. }
            | Self::InvalidFileMode(_)
            | Self::InvalidName(_)
            | Self::Format(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<crate::rcompress::Error> for Error {
    fn from(e: crate::rcompress::Error) -> Self {
        Self::Compression(e)
    }
}

impl From<crate::rbytes::Error> for Error {
    fn from(e: crate::rbytes::Error) -> Self {
        Self::Format(e.to_string())
    }
}

impl From<crate::riofs::Error> for Error {
    fn from(e: crate::riofs::Error) -> Self {
        match e {
            crate::riofs::Error::Io(io) => Self::Io(io),
            crate::riofs::Error::RCompress(comp) => Self::Compression(comp),
            crate::riofs::Error::KeyNotInFile { key, file } => Self::KeyNotFound { key, file },
            crate::riofs::Error::ObjectNotInDirectory(key) => Self::KeyNotFound {
                key,
                file: String::new(),
            },
            crate::riofs::Error::KeyClassMismatch {
                key,
                key_class,
                obj_class,
            } => Self::KeyClassMismatch {
                key,
                key_class,
                obj_class,
            },
            crate::riofs::Error::FileIsOpenedWriteOnly => {
                Self::InvalidFileMode("file is opened write-only".to_string())
            }
            crate::riofs::Error::FileIsOpenedReadOnly => {
                Self::InvalidFileMode("file is opened read-only".to_string())
            }
            crate::riofs::Error::FileIsNotOpened => {
                Self::InvalidFileMode("file is not opened".to_string())
            }
            crate::riofs::Error::NameContainsSlash(s) => {
                Self::InvalidName(format!("name must not contain '/': {s}"))
            }
            crate::riofs::Error::CantDecodeNameCycle(s) => {
                Self::InvalidName(format!("cannot decode namecycle: {s}"))
            }
            crate::riofs::Error::Format(msg) => Self::Format(msg),
            other @ (crate::riofs::Error::TryFromSlice
            | crate::riofs::Error::FileHasAnIncorrectHeaderLength
            | crate::riofs::Error::CantReadDirectoryInfo { .. }
            | crate::riofs::Error::Rbytes(_)
            | crate::riofs::Error::CantLoadKeyPayload(_)
            | crate::riofs::Error::DirectoryNegativeSeekKeys(_)
            | crate::riofs::Error::CantReadAmountOfBytesFromFile { .. }
            | crate::riofs::Error::InvalidPointerToStreamerInfo { .. }
            | crate::riofs::Error::RTypes(_)
            | crate::riofs::Error::Rdict(_)) => Self::Format(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Error;
    use std::error::Error as StdError;

    /// Compile-time assertion helper: the type `E` must implement
    /// `std::error::Error`, `std::fmt::Debug` and `std::fmt::Display`.
    fn assert_std_error<E>()
    where
        E: std::error::Error + std::fmt::Debug + std::fmt::Display,
    {
    }

    #[test]
    fn every_error_enum_implements_display_and_std_error() {
        assert_std_error::<crate::error::Error>();
        assert_std_error::<crate::riofs::Error>();
        assert_std_error::<crate::rbytes::Error>();
        assert_std_error::<crate::rdict::Error>();
        assert_std_error::<crate::rtypes::error::Error>();
        assert_std_error::<crate::rcompress::Error>();
        assert_std_error::<crate::rcolors::Error>();
    }

    #[test]
    fn unified_error_conversions_display_and_source() {
        let io_err = Error::from(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        assert!(matches!(io_err, Error::Io(_)));
        assert!(io_err.source().is_some());
        assert!(io_err.to_string().contains("I/O error"));

        let comp_err = Error::from(crate::rcompress::Error::InvalidCompressionLevel(12));
        assert!(matches!(
            comp_err,
            Error::Compression(crate::rcompress::Error::InvalidCompressionLevel(12))
        ));
        assert!(comp_err.source().is_some());
        assert!(comp_err.to_string().contains("compression error"));

        let rbytes_err = Error::from(crate::rbytes::Error::Misc("bad frame".to_string()));
        assert!(matches!(rbytes_err, Error::Format(_)));
        assert!(rbytes_err.source().is_none());
        assert!(rbytes_err.to_string().contains("bad frame"));

        let riofs_io = Error::from(crate::riofs::Error::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied",
        )));
        assert!(matches!(riofs_io, Error::Io(_)));

        let riofs_comp = Error::from(crate::riofs::Error::RCompress(
            crate::rcompress::Error::UnsupportedCompressionAlgorithm(3),
        ));
        assert!(matches!(
            riofs_comp,
            Error::Compression(crate::rcompress::Error::UnsupportedCompressionAlgorithm(3))
        ));

        let missing_key = Error::from(crate::riofs::Error::KeyNotInFile {
            key: "h1".to_string(),
            file: "out.root".to_string(),
        });
        assert!(matches!(missing_key, Error::KeyNotFound { .. }));
        assert_eq!(missing_key.to_string(), "key `h1` not found in `out.root`");

        let mismatch = Error::from(crate::riofs::Error::KeyClassMismatch {
            key: "h1".to_string(),
            key_class: "TH1D".to_string(),
            obj_class: "TTree".to_string(),
        });
        assert!(matches!(mismatch, Error::KeyClassMismatch { .. }));
        assert!(mismatch.to_string().contains("TH1D"));

        let mode = Error::from(crate::riofs::Error::FileIsOpenedReadOnly);
        assert!(matches!(mode, Error::InvalidFileMode(_)));
        assert!(mode.to_string().contains("read-only"));

        let name = Error::from(crate::riofs::Error::NameContainsSlash("a/b".to_string()));
        assert!(matches!(name, Error::InvalidName(_)));
        assert!(name.to_string().contains("a/b"));

        let header = Error::from(crate::riofs::Error::FileHasAnIncorrectHeaderLength);
        assert!(matches!(header, Error::Format(_)));
        assert!(header.source().is_none());
    }
}
