pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    TypeMismatch { expected: String, given: String },
    BranchNotFound { name: String },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Root Error: {:?}", self)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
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
}
