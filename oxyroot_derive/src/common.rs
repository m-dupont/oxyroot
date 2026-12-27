use syn::{Data, DeriveInput, Fields, FieldsNamed, Ident};

/// Ensure `input` is a struct with named fields, emitting a clear spanned
/// `syn::Error` for tuple structs, unit structs, enums, and unions.
pub(crate) fn require_named_struct<'a>(
    input: &'a DeriveInput,
    macro_name: &str,
) -> syn::Result<&'a FieldsNamed> {
    match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => Ok(fields),
            Fields::Unnamed(_) => Err(syn::Error::new_spanned(
                input,
                format!("tuple structs are not supported by #[derive({macro_name})]"),
            )),
            Fields::Unit => Err(syn::Error::new_spanned(
                input,
                format!("unit structs are not supported by #[derive({macro_name})]"),
            )),
        },
        Data::Enum(_) => Err(syn::Error::new_spanned(
            input,
            format!("enums are not supported by #[derive({macro_name})]"),
        )),
        Data::Union(_) => Err(syn::Error::new_spanned(
            input,
            format!("unions are not supported by #[derive({macro_name})]"),
        )),
    }
}

/// Ensure `input` declares no generic parameters (type, lifetime, or const).
pub(crate) fn reject_generics(input: &DeriveInput, macro_name: &str) -> syn::Result<()> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            format!("generic structs are not supported by #[derive({macro_name})]"),
        ));
    }
    Ok(())
}

/// Extract `(ident, field)` pairs from a [`FieldsNamed`] without panicking.
pub(crate) fn named_fields(fields: &FieldsNamed) -> syn::Result<Vec<(&Ident, &syn::Field)>> {
    fields
        .named
        .iter()
        .map(|f| {
            let ident = f.ident.as_ref().ok_or_else(|| {
                syn::Error::new_spanned(f, "expected a named field with an identifier")
            })?;
            Ok((ident, f))
        })
        .collect()
}
