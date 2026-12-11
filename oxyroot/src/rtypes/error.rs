// generic error

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    ClassNameNotRegisteredInFactory(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::ClassNameNotRegisteredInFactory(s) => {
                write!(f, "class name not registered in factory: {}", s)
            }
        }
    }
}

impl std::error::Error for Error {}
