use proc_macro2::{Ident, TokenStream};
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;

pub(crate) fn write_register_fields_for_write_to_tree(
    fields: &[(&Ident, &syn::Field)],
) -> TokenStream {
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;

        quote_spanned! {
            f.span() => <#field_type as oxyroot::WriteToTree>::register_row_branches(
                tree,
                Some(stringify!(#field_name)),
                layout,
            )?;
        }
    });
    quote!(#(#recurse)*)
}

pub(crate) fn write_row_fields_for_write_to_tree(fields: &[(&Ident, &syn::Field)]) -> TokenStream {
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;

        quote_spanned! {
            f.span() => <#field_type as oxyroot::WriteToTree>::write_row(
                &self.#field_name,
                layout,
                cursor,
                ctx,
            )?;
        }
    });
    quote!(#(#recurse)*)
}
