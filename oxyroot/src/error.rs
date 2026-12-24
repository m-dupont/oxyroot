/// Result type alias using [`Error`].
pub type Result<T> = core::result::Result<T, Error>;

/// Payload for [`Error::TypeMismatch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeMismatchError {
    pub expected: String,
    pub given: String,
}

/// Payload for [`Error::KeyNotFound`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyNotFoundError {
    pub key: String,
    pub file: String,
}

/// Payload for [`Error::KeyClassMismatch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyClassMismatchError {
    pub key: String,
    pub key_class: String,
    pub obj_class: String,
}

/// Payload for [`Error::VersionTooHigh`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionTooHighError {
    pub class: String,
    pub version_read: i16,
    pub max_expected: i16,
}

/// Payload for [`Error::VersionTooLow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionTooLowError {
    pub class: String,
    pub version_read: i16,
    pub min_expected: i16,
}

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
    TypeMismatch(Box<TypeMismatchError>),
    /// Requested branch was not found in the `TTree`.
    BranchNotFound { name: String },
    /// Requested key was not found in the `RootFile`.
    KeyNotFound(Box<KeyNotFoundError>),
    /// Key exists in the file, but its ROOT class does not match the requested type.
    KeyClassMismatch(Box<KeyClassMismatchError>),
    /// Invalid operation for the current file mode (read-only, write-only, or closed/unopened).
    InvalidFileMode(String),
    /// Invalid ROOT object or key name (e.g. containing `'/'` or invalid cycle syntax).
    InvalidName(String),
    /// Object schema version read from the file is higher than the maximum supported version.
    VersionTooHigh(Box<VersionTooHighError>),
    /// Object schema version read from the file is lower than the minimum supported version.
    VersionTooLow(Box<VersionTooLowError>),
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
            Self::TypeMismatch(e) => write!(
                f,
                "type mismatch: expected `{}`, got `{}`",
                e.expected, e.given
            ),
            Self::BranchNotFound { name } => write!(f, "branch not found: `{name}`"),
            Self::KeyNotFound(e) => {
                if e.file.is_empty() {
                    write!(f, "key `{}` not found", e.key)
                } else {
                    write!(f, "key `{}` not found in `{}`", e.key, e.file)
                }
            }
            Self::KeyClassMismatch(e) => write!(
                f,
                "key `{}` has class `{}`, cannot read as `{}`",
                e.key, e.key_class, e.obj_class
            ),
            Self::InvalidFileMode(msg) => write!(f, "invalid file mode: {msg}"),
            Self::InvalidName(msg) => write!(f, "invalid name: {msg}"),
            Self::VersionTooHigh(e) => write!(
                f,
                "version {} for `{}` is higher than maximum supported {}",
                e.version_read, e.class, e.max_expected
            ),
            Self::VersionTooLow(e) => write!(
                f,
                "version {} for `{}` is lower than minimum supported {}",
                e.version_read, e.class, e.min_expected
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
            | Self::TypeMismatch(_)
            | Self::BranchNotFound { .. }
            | Self::KeyNotFound(_)
            | Self::KeyClassMismatch(_)
            | Self::InvalidFileMode(_)
            | Self::InvalidName(_)
            | Self::VersionTooHigh(_)
            | Self::VersionTooLow(_)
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
    use super::{Error, KeyClassMismatchError, KeyNotFoundError};
    use std::error::Error as StdError;

    /// Compile-time assertion helper: `T` must implement
    /// `std::error::Error + Send + Sync + 'static`.
    fn assert_error_traits<T: std::error::Error + Send + Sync + 'static>() {}

    #[test]
    fn error_implements_standard_traits() {
        assert_error_traits::<Error>();
    }

    #[test]
    fn error_size_is_compact() {
        assert!(
            std::mem::size_of::<Error>() <= 32,
            "oxyroot::Error grew to {} bytes (expected <= 32)",
            std::mem::size_of::<Error>()
        );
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

        let missing_key = Error::KeyNotFound(Box::new(KeyNotFoundError {
            key: "h1".to_string(),
            file: "out.root".to_string(),
        }));
        assert_eq!(missing_key.to_string(), "key `h1` not found in `out.root`");

        let mismatch = Error::KeyClassMismatch(Box::new(KeyClassMismatchError {
            key: "h1".to_string(),
            key_class: "TH1D".to_string(),
            obj_class: "TTree".to_string(),
        }));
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
