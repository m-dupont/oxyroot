use crate::OptionByField;
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::Expr;
use syn::spanned::Spanned;
use syn::{Data, Fields};

pub(crate) fn write_struct_for_readtotree(
    data: &Data,
    opts_by_fiels: &OptionByField,
) -> TokenStream {
    match &data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let field_type = &f.ty;

                    match  opts_by_fiels.slicables.get(f.ident.as_ref().unwrap()) {
                        None => {
                                quote_spanned! {
                                    f.span() => #field_name: Box<dyn Iterator<Item=oxyroot::Result<oxyroot::ReadFromTreeResult<#field_type>>> + 'a>,
                                }
                        }
                        Some(s) => {
                            let ty = syn::parse_str::<Expr>(s).unwrap();
                            quote_spanned! {
                                f.span() => #field_name: Box<dyn Iterator<Item=oxyroot::Result<oxyroot::ReadFromTreeResult<#ty>>> + 'a>,
                            }
                        }
                    }


                });
                quote!(#(#recurse)*)
            }
            Fields::Unnamed(_) => {
                unimplemented!("Unnamed")
            }
            Fields::Unit => {
                unimplemented!("Unit")
            }
        },
        Data::Enum(_) => {
            unimplemented!("Enum")
        }
        Data::Union(_) => {
            unimplemented!("Union")
        }
    }
}

pub(crate) fn write_struct_for_readtotree_sliced(
    data: &Data,
    _opts_by_fiels: &OptionByField,
) -> TokenStream {
    match &data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let field_type = &f.ty;



                    quote_spanned! {
                                f.span() =>  #field_name: Box<dyn Iterator<Item=oxyroot::Result<oxyroot::ReadFromTreeResult<Slice<#field_type>>>> + 'a>,
                            }



                });
                quote!(#(#recurse)*)
            }
            Fields::Unnamed(_) => {
                unimplemented!("Unnamed")
            }
            Fields::Unit => {
                unimplemented!("Unit")
            }
        },
        Data::Enum(_) => {
            unimplemented!("Enum")
        }
        Data::Union(_) => {
            unimplemented!("Union")
        }
    }
}

pub(crate) fn write_func_for_readtotree(data: &Data, opts_by_fiels: &OptionByField) -> TokenStream {
    match &data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let branch_names = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let branch_name_ident = format_ident!("bn_{field_name}");
                    let branch_name = match opts_by_fiels.renames.get(f.ident.as_ref().unwrap()) {
                        None => field_name.to_string(),
                        Some(s) => s.to_string(),
                    };

                    let mut let_b =
                        quote_spanned!(f.span() => let b = branch_name.make_child(#branch_name));

                    let global_prefix = opts_by_fiels
                        .global_branch_prefix
                        .get(f.ident.as_ref().unwrap());

                    if let Some(l) = global_prefix {
                        let_b = quote_spanned!(f.span() => #let_b.with_prefix(#l));
                    }

                    let absolute_name = opts_by_fiels.absolute_names.get(f.ident.as_ref().unwrap());

                    if let Some(a) = absolute_name {
                        let_b = quote_spanned!(f.span() => #let_b.make_absolute(#a));
                    }

                    let local_prefix = opts_by_fiels
                        .local_branch_prefix
                        .get(f.ident.as_ref().unwrap());

                    if let Some(l) = local_prefix {
                        let_b = quote_spanned!(f.span() => #let_b.with_prefix(#l));
                    }

                    quote_spanned!(f.span() => let #branch_name_ident =
                        {
                            #let_b;
                            b
                        };
                    )
                });

                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let _branch_name = match  opts_by_fiels.renames.get(f.ident.as_ref().unwrap()) {
                        None => {  field_name.to_string()}
                        Some(s) => {s.to_string()}
                    };
                    let field_type = &f.ty;
                    let branch_name_ident = format_ident!("bn_{field_name}");


                    match  opts_by_fiels.slicables.get(f.ident.as_ref().unwrap()) {
                        None => {
                            quote_spanned! {
                                f.span() =>  #field_name:Box::new(<#field_type>::try_from_branch_tree(tree, #branch_name_ident.into())?)     ,
                            }
                        }
                        Some(s) => {
                            let ty = syn::parse_str::<Expr>(s).unwrap();
                            quote_spanned! {
                                f.span() =>  #field_name:Box::new(<#ty>::try_from_branch_tree_sliced(tree, #branch_name_ident.into())?)     ,
                            }
                        }
                    }


                });
                quote!(  #(#branch_names)*   Ok(Self{  #(#recurse)* }))
            }
            Fields::Unnamed(_) => {
                unimplemented!("Unnamed")
            }
            Fields::Unit => {
                unimplemented!("Unit")
            }
        },
        Data::Enum(_) => {
            unimplemented!("Enum")
        }
        Data::Union(_) => {
            unimplemented!("Union")
        }
    }
}

pub(crate) fn write_func_for_readtotree_sliced(
    data: &Data,
    opts_by_fiels: &OptionByField,
) -> TokenStream {
    match &data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let branch_names = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let branch_name_ident = format_ident!("bn_{field_name}");
                    let branch_name = match opts_by_fiels.renames.get(f.ident.as_ref().unwrap()) {
                        None => field_name.to_string(),
                        Some(s) => s.to_string(),
                    };

                    let mut let_b =
                        quote_spanned!(f.span() => let b = branch_name.make_child(#branch_name));

                    let global_prefix = opts_by_fiels
                        .global_branch_prefix
                        .get(f.ident.as_ref().unwrap());

                    if let Some(l) = global_prefix {
                        let_b = quote_spanned!(f.span() => #let_b.with_prefix(#l));
                    }

                    let absolute_name = opts_by_fiels.absolute_names.get(f.ident.as_ref().unwrap());

                    if let Some(a) = absolute_name {
                        let_b = quote_spanned!(f.span() => #let_b.make_absolute(#a));
                    }

                    let local_prefix = opts_by_fiels
                        .local_branch_prefix
                        .get(f.ident.as_ref().unwrap());

                    if let Some(l) = local_prefix {
                        let_b = quote_spanned!(f.span() => #let_b.with_prefix(#l));
                    }

                    quote_spanned!(f.span() => let #branch_name_ident =
                        {
                            #let_b;
                            b
                        };
                    )
                });

                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let _branch_name = match  opts_by_fiels.renames.get(f.ident.as_ref().unwrap()) {
                        None => {  field_name.to_string()}
                        Some(s) => {s.to_string()}
                    };
                    let field_type = &f.ty;


                    let branch_name_ident = format_ident!("bn_{field_name}");


                    quote_spanned! {
                        f.span() =>  #field_name:Box::new(<Slice<#field_type>>::try_from_branch_tree(tree, #branch_name_ident.into())?)     ,
                    }
                });
                quote!(  #(#branch_names)*   Ok(Self{  #(#recurse)* }))
            }
            Fields::Unnamed(_) => {
                unimplemented!("Unnamed")
            }
            Fields::Unit => {
                unimplemented!("Unit")
            }
        },
        Data::Enum(_) => {
            unimplemented!("Enum")
        }
        Data::Union(_) => {
            unimplemented!("Union")
        }
    }
}

pub(crate) fn write_next_for_readtotree(data: &Data, opts_by_fiels: &OptionByField) -> TokenStream {
    match &data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();

                    match opts_by_fiels.slicables.get(f.ident.as_ref().unwrap()) {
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
                    }
                });
                quote!(  #(#recurse)* )
            }
            Fields::Unnamed(_) => {
                unimplemented!("Unnamed")
            }
            Fields::Unit => {
                unimplemented!("Unit")
            }
        },
        Data::Enum(_) => {
            unimplemented!("Enum")
        }
        Data::Union(_) => {
            unimplemented!("Union")
        }
    }
}

pub(crate) fn write_next_for_readtotree_sliced(name: Ident, data: &Data) -> TokenStream {
    match &data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let get_sliced = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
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
                let get_sliced = quote!(  #(#get_sliced)* );

                let size_checks = fields.named.iter().enumerate().map(|(idx, f)| {
                    let field_name = f.ident.as_ref().unwrap();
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
                let size_checks = quote!(  #(#size_checks)* );

                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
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
                let get_slice_i = quote!(  #(#recurse)* );

                let recurse = fields.named.iter().map(|f| {
                    let field_name = f.ident.as_ref().unwrap();
                    let field_namei = format_ident!("{field_name}i");
                    quote_spanned! {
                        f.span() => #field_name: #field_namei,
                    }
                });
                let ret = quote!(  #(#recurse)* );

                let init_size = if fields.named.is_empty() {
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
                        let  p = #name {
                            #ret
                        };
                        v.push(p);
                    }
                    Some(Ok(oxyroot::ReadFromTreeResult::Slice(Slice::new(v))))
                )
            }
            Fields::Unnamed(_) => {
                unimplemented!("Unnamed")
            }
            Fields::Unit => {
                unimplemented!("Unit")
            }
        },
        Data::Enum(_) => {
            unimplemented!("Enum")
        }
        Data::Union(_) => {
            unimplemented!("Union")
        }
    }
}
