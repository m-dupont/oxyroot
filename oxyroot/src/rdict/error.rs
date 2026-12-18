pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    CanNotFoundProperty(String),
    CanNotFoundClass(String),
    ReadDump(String),
    /// A streamer construct oxyroot cannot (yet) marshal, unmarshal or
    /// generate a `TStreamerInfo` for (unsupported element version, STL
    /// container kind, unsupported field type, recursion limit, ...).
    Unsupported(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::CanNotFoundProperty(s) => {
                write!(f, "can not find streamer property: {}", s)
            }
            Error::CanNotFoundClass(s) => {
                write!(f, "can not find streamer class: {}", s)
            }
            Error::ReadDump(s) => {
                write!(f, "streamer read dump error: {}", s)
            }
            Error::Unsupported(s) => {
                write!(f, "unsupported streamer construct: {}", s)
            }
        }
    }
}

impl std::error::Error for Error {}
