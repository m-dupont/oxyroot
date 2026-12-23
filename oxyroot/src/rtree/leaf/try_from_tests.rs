use super::Leaf;
use crate::rtypes::FactoryItemRead;

/// A `TNamed` factory object is not a `TLeaf*`: `Leaf::try_from` must
/// return `Err(Error::Format(_))` mentioning the actual class, never
/// `todo!()`.
#[test]
fn leaf_try_from_wrong_class_returns_error() {
    let obj: Box<dyn FactoryItemRead> = Box::new(crate::rbase::Named::default());
    let err = Leaf::try_from(obj).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
    assert!(
        err.to_string().contains("TNamed"),
        "unexpected error message: {err}"
    );
}
