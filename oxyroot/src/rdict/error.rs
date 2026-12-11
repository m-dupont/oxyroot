pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    StreamerCanNotFoundProperty(String),
    StreamerCanNotFoundClass(String),
    StreamerReadDumpError(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::StreamerCanNotFoundProperty(s) => {
                write!(f, "can not find streamer property: {}", s)
            }
            Error::StreamerCanNotFoundClass(s) => {
                write!(f, "can not find streamer class: {}", s)
            }
            Error::StreamerReadDumpError(s) => {
                write!(f, "streamer read dump error: {}", s)
            }
        }
    }
}

impl std::error::Error for Error {}
