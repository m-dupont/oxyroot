/// Result type alias using [`Error`].
pub type Result<T> = core::result::Result<T, Error>;

/// Unified error type returned by `oxyroot` APIs.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// Underlying I/O error.
    Io(std::io::Error),
    /// The requested compression algorithm is not supported.
    UnsupportedCompressionAlgorithm(i32),
    /// Compression level must be in `1..=9`.
    InvalidCompressionLevel(u8),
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
    /// Object schema version read from the file is higher than the maximum supported version.
    VersionTooHigh {
        class: String,
        version_read: i16,
        max_expected: i16,
    },
    /// Object schema version read from the file is lower than the minimum supported version.
    VersionTooLow {
        class: String,
        version_read: i16,
        min_expected: i16,
    },
    /// A streamer construct `oxyroot` cannot marshal, unmarshal, or generate a `TStreamerInfo` for.
    Unsupported(String),
    /// Requested streamer class was not found in the streamer database.
    StreamerClassNotFound(String),
    /// Class name is not registered in the object factory.
    ClassNameNotRegisteredInFactory(String),
    /// Invalid UTF-8 encountered while decoding a string from a ROOT buffer.
    Utf8(std::str::Utf8Error),
    /// Integer conversion failed while decoding or encoding a ROOT structure.
    TryFromInt(std::num::TryFromIntError),
    /// Slice-to-array conversion failed while reading from a buffer.
    TryFromSlice(std::array::TryFromSliceError),
    /// Binary format, streamer metadata, or decoding error.
    Format(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::UnsupportedCompressionAlgorithm(alg) => {
                write!(f, "compression algorithm {alg} is not supported")
            }
            Self::InvalidCompressionLevel(level) => {
                write!(
                    f,
                    "compression level {level} is out of range (expected 1..=9)"
                )
            }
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
            Self::VersionTooHigh {
                class,
                version_read,
                max_expected,
            } => write!(
                f,
                "version {version_read} for `{class}` is higher than maximum supported {max_expected}"
            ),
            Self::VersionTooLow {
                class,
                version_read,
                min_expected,
            } => write!(
                f,
                "version {version_read} for `{class}` is lower than minimum supported {min_expected}"
            ),
            Self::Unsupported(msg) => write!(f, "unsupported ROOT construct: {msg}"),
            Self::StreamerClassNotFound(name) => {
                write!(f, "can not find streamer class: {name}")
            }
            Self::ClassNameNotRegisteredInFactory(name) => {
                write!(f, "class name not registered in factory: {name}")
            }
            Self::Utf8(e) => write!(f, "invalid UTF-8: {e}"),
            Self::TryFromInt(e) => write!(f, "integer conversion error: {e}"),
            Self::TryFromSlice(e) => write!(f, "slice conversion error: {e}"),
            Self::Format(msg) => write!(f, "ROOT format error: {msg}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Utf8(e) => Some(e),
            Self::TryFromInt(e) => Some(e),
            Self::TryFromSlice(e) => Some(e),
            Self::UnsupportedCompressionAlgorithm(_)
            | Self::InvalidCompressionLevel(_)
            | Self::TypeMismatch { .. }
            | Self::BranchNotFound { .. }
            | Self::KeyNotFound { .. }
            | Self::KeyClassMismatch { .. }
            | Self::InvalidFileMode(_)
            | Self::InvalidName(_)
            | Self::VersionTooHigh { .. }
            | Self::VersionTooLow { .. }
            | Self::Unsupported(_)
            | Self::StreamerClassNotFound(_)
            | Self::ClassNameNotRegisteredInFactory(_)
            | Self::Format(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<std::str::Utf8Error> for Error {
    fn from(e: std::str::Utf8Error) -> Self {
        Self::Utf8(e)
    }
}

impl From<std::num::TryFromIntError> for Error {
    fn from(e: std::num::TryFromIntError) -> Self {
        Self::TryFromInt(e)
    }
}

impl From<std::array::TryFromSliceError> for Error {
    fn from(e: std::array::TryFromSliceError) -> Self {
        Self::TryFromSlice(e)
    }
}

#[cfg(test)]
mod tests {
    use super::Error;
    use std::error::Error as StdError;

    /// Compile-time assertion helper: `T` must implement
    /// `std::error::Error + Send + Sync + 'static`.
    fn assert_error_traits<T: std::error::Error + Send + Sync + 'static>() {}

    #[test]
    fn error_implements_standard_traits() {
        assert_error_traits::<Error>();
    }

    #[test]
    fn unified_error_display_and_source() {
        let io_err = Error::from(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        assert!(matches!(io_err, Error::Io(_)));
        assert!(io_err.source().is_some());
        assert!(io_err.to_string().contains("I/O error"));

        let comp_alg = Error::UnsupportedCompressionAlgorithm(3);
        assert!(comp_alg.source().is_none());
        assert!(!comp_alg.to_string().is_empty());
        assert!(comp_alg.to_string().contains('3'));

        let comp_lvl = Error::InvalidCompressionLevel(12);
        assert!(comp_lvl.source().is_none());
        assert!(!comp_lvl.to_string().is_empty());
        assert!(comp_lvl.to_string().contains("12"));

        let missing_key = Error::KeyNotFound {
            key: "h1".to_string(),
            file: "out.root".to_string(),
        };
        assert_eq!(missing_key.to_string(), "key `h1` not found in `out.root`");

        let mismatch = Error::KeyClassMismatch {
            key: "h1".to_string(),
            key_class: "TH1D".to_string(),
            obj_class: "TTree".to_string(),
        };
        assert!(mismatch.to_string().contains("TH1D"));

        let mode = Error::InvalidFileMode("file is opened read-only".to_string());
        assert!(mode.to_string().contains("read-only"));

        let name = Error::InvalidName("name must not contain '/': a/b".to_string());
        assert!(name.to_string().contains("a/b"));

        let fmt = Error::Format("bad frame".to_string());
        assert!(fmt.source().is_none());
        assert!(fmt.to_string().contains("bad frame"));

        let utf8_bytes = std::hint::black_box([0xffu8]);
        let utf8_err = Error::from(std::str::from_utf8(&utf8_bytes).unwrap_err());
        assert!(matches!(utf8_err, Error::Utf8(_)));
        assert!(utf8_err.source().is_some());
        assert!(!utf8_err.to_string().is_empty());

        let int_err = Error::from(u8::try_from(300i32).unwrap_err());
        assert!(matches!(int_err, Error::TryFromInt(_)));
        assert!(int_err.source().is_some());
        assert!(!int_err.to_string().is_empty());

        let slice: &[u8] = &[1, 2];
        let slice_err = Error::from(<[u8; 4]>::try_from(slice).unwrap_err());
        assert!(matches!(slice_err, Error::TryFromSlice(_)));
        assert!(slice_err.source().is_some());
        assert!(!slice_err.to_string().is_empty());
    }
}
