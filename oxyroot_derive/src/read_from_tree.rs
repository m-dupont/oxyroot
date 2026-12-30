use crate::OptionByField;
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;

pub(crate) fn write_struct_for_readtotree(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> TokenStream {
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;

        match opts_by_fields.slicables.get(*field_name) {
            None => {
                quote_spanned! {
                    f.span() => #field_name: Box<dyn Iterator<Item=oxyroot::Result<oxyroot::ReadFromTreeResult<#field_type>>> + 'a>,
                }
            }
            Some(ty) => {
                quote_spanned! {
                    f.span() => #field_name: Box<dyn Iterator<Item=oxyroot::Result<oxyroot::ReadFromTreeResult<#ty>>> + 'a>,
                }
            }
        }
    });
    quote!(#(#recurse)*)
}

pub(crate) fn write_struct_for_readtotree_sliced(fields: &[(&Ident, &syn::Field)]) -> TokenStream {
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;

        quote_spanned! {
            f.span() => #field_name: Box<dyn Iterator<Item=oxyroot::Result<oxyroot::ReadFromTreeResult<Slice<#field_type>>>> + 'a>,
        }
    });
    quote!(#(#recurse)*)
}

fn build_branch_names(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> Vec<TokenStream> {
    fields
        .iter()
        .map(|(field_name, f)| {
            let branch_name_ident = format_ident!("bn_{field_name}");
            let branch_name = match opts_by_fields.renames.get(*field_name) {
                None => field_name.to_string(),
                Some(s) => s.to_string(),
            };

            let mut let_b =
                quote_spanned!(f.span() => let b = branch_name.make_child(#branch_name));

            if let Some(l) = opts_by_fields.global_branch_prefix.get(*field_name) {
                let_b = quote_spanned!(f.span() => #let_b.with_prefix(#l));
            }

            if let Some(a) = opts_by_fields.absolute_names.get(*field_name) {
                let_b = quote_spanned!(f.span() => #let_b.make_absolute(#a));
            }

            if let Some(l) = opts_by_fields.local_branch_prefix.get(*field_name) {
                let_b = quote_spanned!(f.span() => #let_b.with_prefix(#l));
            }

            quote_spanned!(f.span() => let #branch_name_ident =
                {
                    #let_b;
                    b
                };
            )
        })
        .collect()
}

pub(crate) fn write_func_for_readtotree(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> TokenStream {
    let branch_names = build_branch_names(fields, opts_by_fields);
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;
        let branch_name_ident = format_ident!("bn_{field_name}");

        match opts_by_fields.slicables.get(*field_name) {
            None => {
                quote_spanned! {
                    f.span() => #field_name: Box::new(<#field_type>::from_branch_tree(tree, #branch_name_ident.into())?),
                }
            }
            Some(ty) => {
                quote_spanned! {
                    f.span() => #field_name: Box::new(<#ty>::from_branch_tree_sliced(tree, #branch_name_ident.into())?),
                }
            }
        }
    });
    quote!(#(#branch_names)* Ok(Self { #(#recurse)* }))
}

pub(crate) fn write_func_for_readtotree_sliced(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> TokenStream {
    let branch_names = build_branch_names(fields, opts_by_fields);
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;
        let branch_name_ident = format_ident!("bn_{field_name}");

        quote_spanned! {
            f.span() => #field_name: Box::new(<Slice<#field_type>>::from_branch_tree(tree, #branch_name_ident.into())?),
        }
    });
    quote!(#(#branch_names)* Ok(Self { #(#recurse)* }))
}

pub(crate) fn write_func_for_readtotree_range(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> TokenStream {
    let branch_names = build_branch_names(fields, opts_by_fields);
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;
        let branch_name_ident = format_ident!("bn_{field_name}");

        match opts_by_fields.slicables.get(*field_name) {
            None => {
                quote_spanned! {
                    f.span() => #field_name: Box::new(<#field_type>::from_branch_tree_range(tree, #branch_name_ident.into(), range.clone())?),
                }
            }
            Some(ty) => {
                quote_spanned! {
                    f.span() => #field_name: Box::new(<#ty>::from_branch_tree_sliced_range(tree, #branch_name_ident.into(), range.clone())?),
                }
            }
        }
    });
    quote!(#(#branch_names)* Ok(Self { #(#recurse)* }))
}

pub(crate) fn write_func_for_readtotree_sliced_range(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> TokenStream {
    let branch_names = build_branch_names(fields, opts_by_fields);
    let recurse = fields.iter().map(|(field_name, f)| {
        let field_type = &f.ty;
        let branch_name_ident = format_ident!("bn_{field_name}");

        quote_spanned! {
            f.span() => #field_name: Box::new(<Slice<#field_type>>::from_branch_tree_range(tree, #branch_name_ident.into(), range.clone())?),
        }
    });
    quote!(#(#branch_names)* Ok(Self { #(#recurse)* }))
}

pub(crate) fn write_next_for_readtotree(
    fields: &[(&Ident, &syn::Field)],
    opts_by_fields: &OptionByField,
) -> TokenStream {
    let recurse =
        fields.iter().map(
            |(field_name, f)| match opts_by_fields.slicables.get(*field_name) {
                None => {
                    quote_spanned! {
                        f.span() => #field_name: match self.#field_name.next()? {
                            Ok(res) => match res.try_unwrap() {
                                Ok(v) => v,
                                Err(e) => return Some(Err(e)),
                            },
                            Err(e) => return Some(Err(e)),
                        },
                    }
                }
                Some(_) => {
                    quote_spanned! {
                        f.span() => #field_name: match self.#field_name.next()? {
                            Ok(res) => match res.try_unwrap_slice() {
                                Ok(v) => v.into(),
                                Err(e) => return Some(Err(e)),
                            },
                            Err(e) => return Some(Err(e)),
                        },
                    }
                }
            },
        );
    quote!(#(#recurse)*)
}

pub(crate) fn write_next_for_readtotree_sliced(
    name: Ident,
    fields: &[(&Ident, &syn::Field)],
) -> TokenStream {
    let get_sliced = fields.iter().map(|(field_name, f)| {
        quote_spanned! {
            f.span() =>
                let #field_name = match self.#field_name.next()? {
                    Ok(res) => match res.try_unwrap() {
                        Ok(v) => v,
                        Err(e) => return Some(Err(e)),
                    },
                    Err(e) => return Some(Err(e)),
                };
        }
    });
    let get_sliced = quote!(#(#get_sliced)*);

    let size_checks = fields.iter().enumerate().map(|(idx, (field_name, f))| {
        let field_name_str = field_name.to_string();
        if idx == 0 {
            quote_spanned! {
                f.span() =>
                    let _size_slice = #field_name.inner().len();
            }
        } else {
            quote_spanned! {
                f.span() =>
                    if #field_name.inner().len() != _size_slice {
                        return Some(Err(oxyroot::Error::Format(format!(
                            "mismatched slice length for field `{}`: expected {}, got {}",
                            #field_name_str,
                            _size_slice,
                            #field_name.inner().len()
                        ))));
                    }
            }
        }
    });
    let size_checks = quote!(#(#size_checks)*);

    let get_slice_i = fields.iter().map(|(field_name, f)| {
        let field_name_str = field_name.to_string();
        let field_namei = format_ident!("{field_name}i");
        quote_spanned! {
            f.span() => let #field_namei = match #field_name.inner().get(i).copied() {
                Some(v) => v,
                None => {
                    return Some(Err(oxyroot::Error::Format(format!(
                        "slice index {} out of bounds for field `{}` (len {})",
                        i,
                        #field_name_str,
                        #field_name.inner().len()
                    ))));
                }
            };
        }
    });
    let get_slice_i = quote!(#(#get_slice_i)*);

    let ret = fields.iter().map(|(field_name, f)| {
        let field_namei = format_ident!("{field_name}i");
        quote_spanned! {
            f.span() => #field_name: #field_namei,
        }
    });
    let ret = quote!(#(#ret)*);

    let init_size = if fields.is_empty() {
        quote!(let _size_slice: usize = 0;)
    } else {
        quote!()
    };

    quote!(
        #get_sliced
        #init_size
        #size_checks
        let mut v = Vec::new();
        for i in 0.._size_slice {
            #get_slice_i
            let p = #name {
                #ret
            };
            v.push(p);
        }
        Some(Ok(oxyroot::ReadFromTreeResult::Slice(Slice::new(v))))
    )
}
