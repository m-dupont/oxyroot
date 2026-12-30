use darling::util::SpannedValue;
use darling::{FromDeriveInput, FromField, ast};
use proc_macro2::{Ident, TokenStream};
use std::collections::HashMap;

use quote::{format_ident, quote};
use syn::{DeriveInput, parse_macro_input};

mod common;
mod marshaler;
mod read_from_tree;
mod write_to_tree;

use common::{named_fields, reject_generics, require_named_struct};
use read_from_tree::{
    write_func_for_readtotree, write_func_for_readtotree_range, write_func_for_readtotree_sliced,
    write_func_for_readtotree_sliced_range, write_next_for_readtotree,
    write_next_for_readtotree_sliced, write_struct_for_readtotree,
    write_struct_for_readtotree_sliced,
};
use write_to_tree::{write_register_fields_for_write_to_tree, write_row_fields_for_write_to_tree};

#[derive(FromDeriveInput, Debug)]
#[darling(attributes(oxyroot))]
struct GOpts {
    branch_prefix: Option<String>,
    slicable: Option<bool>,
    data: ast::Data<(), FOpts>,
}

#[derive(FromField, Default, Debug)]
#[darling(default, attributes(oxyroot))]
struct FOpts {
    rename: Option<String>,
    branch_prefix: Option<String>,
    absolute_name: Option<String>,
    slicable: Option<SpannedValue<String>>,
    ident: Option<syn::Ident>,
}

#[derive(Default, Debug)]
struct OptionByField {
    renames: HashMap<Ident, String>,
    local_branch_prefix: HashMap<Ident, String>,
    global_branch_prefix: HashMap<Ident, String>,
    absolute_names: HashMap<Ident, String>,
    slicables: HashMap<Ident, syn::Type>,
}

/// Derive macro for reading struct fields from a `TTree` (`oxyroot::ReadFromTree`).
///
/// Supports structs with named fields only. Branch names and types are deduced from
/// field identifiers and types, and can be customized with `#[oxyroot(...)]` attributes.
///
/// ## Basic usage
///
/// ```no_run
/// use oxyroot::{ReadFromTree, RootFile};
///
/// #[derive(ReadFromTree)]
/// struct MyStruct {
///     a: i32,     // read from branch "a"
///     s: String,  // read from branch "s"
/// }
///
/// let mut file = RootFile::open("in.root").unwrap();
/// let tree = file.get_tree("tree").unwrap();
/// MyStruct::from_tree(&tree).unwrap().for_each(|m| {
///     let m: MyStruct = m.unwrap();
///     let _ = m;
/// });
/// ```
///
/// ## Nested structures
///
/// ```no_run
/// use oxyroot::{ReadFromTree, RootFile};
///
/// #[derive(ReadFromTree)]
/// struct NestedStruct {
///     a: i32,     // read from branch "s.a"
///     s: String,  // read from branch "s.s"
/// }
///
/// #[derive(ReadFromTree)]
/// struct MyStruct {
///     s: NestedStruct, // constructed from branches "s.a" and "s.s"
///     i: i32,          // read from branch "i"
/// }
///
/// let mut file = RootFile::open("in.root").unwrap();
/// let tree = file.get_tree("tree").unwrap();
/// MyStruct::from_tree(&tree).unwrap().for_each(|m| {
///     let m: MyStruct = m.unwrap();
///     let _ = m;
/// });
/// ```
///
/// ## Attributes
///
/// | Scope | Attribute | Effect |
/// |---|---|---|
/// | Struct | `#[oxyroot(branch_prefix = "pfx_")]` | Prepends `"pfx_"` to every field's branch name (after any parent `name.`) |
/// | Struct | `#[oxyroot(slicable)]` | Allows this struct to be read as `Vec<Self>` from parallel split branches (safe to keep when also used as a plain field) |
/// | Field | `#[oxyroot(rename = "name")]` | Uses `"name"` instead of the field identifier as the base branch name |
/// | Field | `#[oxyroot(branch_prefix = "pfx_")]` | Sets or overrides the branch prefix for this single field |
/// | Field | `#[oxyroot(absolute_name = "full")]` | Ignores any parent struct path and any struct-level `branch_prefix` |
/// | Field | `#[oxyroot(slicable = "TypeName")]` | Marks a `Vec<TypeName>` field whose element struct `TypeName` has `#[oxyroot(slicable)]` (argument is the **Rust type name**, not a branch name) |
///
/// ### Branch name resolution order
///
/// 1. Start from `parent.<field_or_rename>` (or `<field_or_rename>` at the root struct).
/// 2. Apply struct-level `#[oxyroot(branch_prefix = "...")]` before `<field_or_rename>`.
/// 3. Apply field-level `#[oxyroot(absolute_name = "...")]`, clearing parent path and struct-level prefix.
/// 4. Apply field-level `#[oxyroot(branch_prefix = "...")]` last (even after `absolute_name`).
///
/// ### Examples
///
/// #### Renaming, prefixes, and `absolute_name`
///
/// ```no_run
/// use oxyroot::ReadFromTree;
///
/// #[derive(ReadFromTree)]
/// #[oxyroot(branch_prefix = "branch_")]
/// struct MyStruct {
///     a: i32,                              // reads "branch_a"
///     #[oxyroot(rename = "x")]
///     b: i32,                              // reads "branch_x"
///     #[oxyroot(branch_prefix = "local_")]
///     c: f64,                              // reads "local_c"
///     #[oxyroot(absolute_name = "zweig_s")]
///     s: String,                           // reads "zweig_s"
/// }
/// ```
///
/// #### Split `std::vector<T>` with `slicable`
///
/// Annotate the element struct with `#[oxyroot(slicable)]` and the parent `Vec<Point>` field
/// with `#[oxyroot(slicable = "Point")]`:
///
/// ```no_run
/// use oxyroot::ReadFromTree;
///
/// #[derive(ReadFromTree)]
/// #[oxyroot(slicable)]
/// struct Point {
///     x: i32, // reads "points.x"
///     y: i32, // reads "points.y"
/// }
///
/// #[derive(ReadFromTree)]
/// struct SeveralPoints {
///     #[oxyroot(slicable = "Point")]
///     points: Vec<Point>, // reads "points.x" and "points.y" into Vec<Point>
/// }
/// ```
///
/// This combination reads a `TTree` created from C++ classes such as:
///
/// ```cpp
/// class Point {
/// public:
///     int x = 0;
///     int y = 0;
/// };
///
/// class SeveralPoints {
/// public:
///     std::vector<Point> points;
/// };
/// ```
#[proc_macro_derive(ReadFromTree, attributes(oxyroot))]
pub fn derive_ead_from_tree(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_read_from_tree(input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_read_from_tree(input: DeriveInput) -> syn::Result<TokenStream> {
    let fields_named = require_named_struct(&input, "ReadFromTree")?;
    reject_generics(&input, "ReadFromTree")?;
    let fields = named_fields(fields_named)?;

    let opts = GOpts::from_derive_input(&input).map_err(syn::Error::from)?;
    let struct_opts = opts.data.as_ref().take_struct().ok_or_else(|| {
        syn::Error::new_spanned(&input, "expected a struct for #[derive(ReadFromTree)]")
    })?;

    let mut opts_by_fields = OptionByField::default();
    for (f, (syn_ident, syn_field)) in struct_opts.fields.iter().zip(fields.iter()) {
        let original_name = f.ident.as_ref().unwrap_or(*syn_ident);
        let final_name = match &f.rename {
            None => original_name.to_string(),
            Some(i) => i.to_string(),
        };
        opts_by_fields
            .renames
            .insert(original_name.clone(), final_name);

        if let Some(l) = &f.branch_prefix {
            opts_by_fields
                .local_branch_prefix
                .insert(original_name.clone(), l.to_string());
        }

        if let Some(g) = &opts.branch_prefix {
            opts_by_fields
                .global_branch_prefix
                .insert(original_name.clone(), g.to_string());
        }

        if let Some(a) = &f.absolute_name {
            opts_by_fields
                .absolute_names
                .insert(original_name.clone(), a.to_string());
        }

        if let Some(sv) = &f.slicable {
            let ty = syn::parse_str::<syn::Type>(sv.as_str()).map_err(|e| {
                syn::Error::new(
                    sv.span(),
                    format!(
                        "invalid type `{}` in `#[oxyroot(slicable = \"...\")]` on field `{}`: {e}",
                        sv.as_str(),
                        syn_ident
                    ),
                )
            })?;
            let _ = syn_field;
            opts_by_fields.slicables.insert(original_name.clone(), ty);
        }
    }

    let name = &input.ident;
    let slicable = opts.slicable.unwrap_or(false);

    let func = write_func_for_readtotree(&fields, &opts_by_fields);
    let func_range = write_func_for_readtotree_range(&fields, &opts_by_fields);
    let func_sliced = write_func_for_readtotree_sliced(&fields, &opts_by_fields);
    let func_sliced_range = write_func_for_readtotree_sliced_range(&fields, &opts_by_fields);
    let stru = write_struct_for_readtotree(&fields, &opts_by_fields);
    let stru_sliced = write_struct_for_readtotree_sliced(&fields);

    let next = write_next_for_readtotree(&fields, &opts_by_fields);
    let next_sliced = write_next_for_readtotree_sliced(name.clone(), &fields);

    let iterator_name = format_ident!("{name}Iterator");
    let iterator_name_sliced = format_ident!("{name}IteratorSliced");

    let iterator = if slicable {
        quote!(
            use oxyroot::Slice;
            struct #iterator_name_sliced<'a> {
                #stru_sliced
            }

            impl<'a> #iterator_name_sliced<'a> {
                fn new(
                    tree: &'a oxyroot::ReaderTree,
                    branch_name: oxyroot::BranchName,
                ) -> oxyroot::Result<Self> {
                    use oxyroot::ReadFromTree;
                    #func_sliced
                }
            }

            impl Iterator for #iterator_name_sliced<'_> {
                type Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>;
                fn next(&mut self) -> Option<Self::Item> {
                    #next_sliced
                }
            }
        )
    } else {
        quote!()
    };

    let iterator_range = if slicable {
        quote!(
            use oxyroot::Slice;
            struct #iterator_name_sliced<'a> {
                #stru_sliced
            }

            impl<'a> #iterator_name_sliced<'a> {
                fn new(
                    tree: &'a oxyroot::ReaderTree,
                    branch_name: oxyroot::BranchName,
                    range: std::ops::Range<u64>,
                ) -> oxyroot::Result<Self> {
                    use oxyroot::ReadFromTree;
                    #func_sliced_range
                }
            }

            impl Iterator for #iterator_name_sliced<'_> {
                type Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>;
                fn next(&mut self) -> Option<Self::Item> {
                    #next_sliced
                }
            }
        )
    } else {
        quote!()
    };

    let ok = if slicable {
        quote!(#iterator_name_sliced::new(tree, branch_name))
    } else {
        quote!(#iterator_name::new(tree, branch_name))
    };

    let ok_range = if slicable {
        quote!(#iterator_name_sliced::new(tree, branch_name, range))
    } else {
        quote!(#iterator_name::new(tree, branch_name, range))
    };

    Ok(quote!(
        impl<'a> oxyroot::ReadFromTree<'a> for #name {
            fn from_branch_tree(
                tree: &'a oxyroot::ReaderTree,
                branch_name: oxyroot::BranchName,
            ) -> oxyroot::Result<
                impl Iterator<Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>> + 'a,
            > {
                use oxyroot::ReadFromTreeResult;
                struct #iterator_name<'a> {
                    #stru
                }

                impl<'a> #iterator_name<'a> {
                    fn new(
                        tree: &'a oxyroot::ReaderTree,
                        branch_name: oxyroot::BranchName,
                    ) -> oxyroot::Result<Self> {
                        use oxyroot::ReadFromTree;
                        #func
                    }
                }

                impl Iterator for #iterator_name<'_> {
                    type Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>;
                    fn next(&mut self) -> Option<Self::Item> {
                        Some(Ok(oxyroot::ReadFromTreeResult::OneValue(#name { #next })))
                    }
                }

                #iterator_name::new(tree, branch_name)
            }

            fn from_branch_tree_sliced(
                tree: &'a oxyroot::ReaderTree,
                branch_name: oxyroot::BranchName,
            ) -> oxyroot::Result<
                impl Iterator<Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>> + 'a,
            > {
                use oxyroot::ReadFromTreeResult;
                struct #iterator_name<'a> {
                    #stru
                }

                impl<'a> #iterator_name<'a> {
                    fn new(
                        tree: &'a oxyroot::ReaderTree,
                        branch_name: oxyroot::BranchName,
                    ) -> oxyroot::Result<Self> {
                        use oxyroot::ReadFromTree;
                        #func
                    }
                }

                impl Iterator for #iterator_name<'_> {
                    type Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>;
                    fn next(&mut self) -> Option<Self::Item> {
                        Some(Ok(oxyroot::ReadFromTreeResult::OneValue(#name { #next })))
                    }
                }

                #iterator

                #ok
            }

            fn from_branch_tree_range(
                tree: &'a oxyroot::ReaderTree,
                branch_name: oxyroot::BranchName,
                range: std::ops::Range<u64>,
            ) -> oxyroot::Result<
                impl Iterator<Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>> + 'a,
            > {
                use oxyroot::ReadFromTreeResult;
                struct #iterator_name<'a> {
                    #stru
                }

                impl<'a> #iterator_name<'a> {
                    fn new(
                        tree: &'a oxyroot::ReaderTree,
                        branch_name: oxyroot::BranchName,
                        range: std::ops::Range<u64>,
                    ) -> oxyroot::Result<Self> {
                        use oxyroot::ReadFromTree;
                        #func_range
                    }
                }

                impl Iterator for #iterator_name<'_> {
                    type Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>;
                    fn next(&mut self) -> Option<Self::Item> {
                        Some(Ok(oxyroot::ReadFromTreeResult::OneValue(#name { #next })))
                    }
                }

                #iterator_name::new(tree, branch_name, range)
            }

            fn from_branch_tree_sliced_range(
                tree: &'a oxyroot::ReaderTree,
                branch_name: oxyroot::BranchName,
                range: std::ops::Range<u64>,
            ) -> oxyroot::Result<
                impl Iterator<Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>> + 'a,
            > {
                use oxyroot::ReadFromTreeResult;
                struct #iterator_name<'a> {
                    #stru
                }

                impl<'a> #iterator_name<'a> {
                    fn new(
                        tree: &'a oxyroot::ReaderTree,
                        branch_name: oxyroot::BranchName,
                        range: std::ops::Range<u64>,
                    ) -> oxyroot::Result<Self> {
                        use oxyroot::ReadFromTree;
                        #func_range
                    }
                }

                impl Iterator for #iterator_name<'_> {
                    type Item = oxyroot::Result<oxyroot::ReadFromTreeResult<#name>>;
                    fn next(&mut self) -> Option<Self::Item> {
                        Some(Ok(oxyroot::ReadFromTreeResult::OneValue(#name { #next })))
                    }
                }

                #iterator_range

                #ok_range
            }
        }
    ))
}

/// Derive `Marshaler` for a custom struct, making it writable as a
/// `TBranchElement` hierarchy with ROOT-compliant `TStreamerInfo` metadata.
///
/// By default, `WriterTree::new_branch` writes a splittable struct as a split
/// (columnar) hierarchy at `DEFAULT_SPLIT_LEVEL` (`99`, ROOT `Unroll`
/// convention); pass `0` to `WriterTree::new_branch_with_split` to force an
/// unsplit (`splitlevel = 0`) branch.
///
/// Supported field types:
/// - Rust primitives (`i8`..`i64`, `u8`..`u64`, `f32`, `f64`, `bool`)
/// - `String` (written as `std::string`)
/// - 1D fixed-size arrays `[T; N]`
/// - `Vec<T>` (written as `std::vector<T>`, including `Vec<String>` and `Vec<bool>`)
/// - Nested custom structs that also derive/implement `Marshaler`, as well as
///   `[Inner; N]` and `Vec<Inner>`
///
/// Customise with `#[oxyroot(class_name = "...")]` (struct level) and
/// `#[oxyroot(rename = "...")]` (field level).
///
/// ```no_run
/// use oxyroot::Marshaler;
///
/// #[derive(Marshaler)]
/// #[oxyroot(class_name = "MyData")]
/// struct MyData {
///     b: bool,
///     i: i32,
///     label: String,
///     arr: [f32; 4],
///     hits: Vec<f32>,
///     #[oxyroot(rename = "fDoub")]
///     d: f64,
/// }
/// ```
#[proc_macro_derive(Marshaler, attributes(oxyroot))]
pub fn derive_marshaller(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    marshaler::derive_marshaller(input)
}

/// Derive macro for writing struct fields across multiple `TTree` branches
/// (`oxyroot::WriteToTree`).
///
/// Branch names and types are deduced from named struct fields. Derived types
/// work both with iterator-based `WriterTree` (`MyStruct::to_tree`) and with
/// streaming push `TreeFiller` (`fill`, `fill_batch`, `fill_iter`,
/// `auto_save`, `finish`).
///
/// ## Iterator-based writing (`WriterTree`)
///
/// ```no_run
/// use oxyroot::{RootFile, WriteToTree, WriterTree};
///
/// #[derive(WriteToTree)]
/// struct MyStruct {
///     a: i32,     // written to branch "a" as a 32-bit integer
///     s: String,  // written to branch "s" as a string
/// }
///
/// let mut f = RootFile::create("out.root").unwrap();
/// let mut tree = WriterTree::new("tree");
/// let it = vec![
///     MyStruct { a: 0, s: "a".to_string() },
///     MyStruct { a: 1, s: "b".to_string() },
/// ].into_iter();
/// MyStruct::to_tree(it, &mut tree).unwrap();
/// tree.write(&mut f).unwrap();
/// f.close().unwrap();
/// ```
///
/// ## Streaming push writing (`TreeFiller`)
///
/// ```no_run
/// use oxyroot::{RootFile, TreeFiller, WriteToTree};
///
/// #[derive(WriteToTree)]
/// struct Event {
///     id: i32,
///     energy: f64,
/// }
///
/// let mut f = RootFile::create("events.root").unwrap();
/// let mut filler = TreeFiller::<Event>::new(&mut f, "events").unwrap();
/// filler.fill(&Event { id: 0, energy: 12.5 }).unwrap();
/// filler.finish().unwrap();
/// f.close().unwrap();
/// ```
#[proc_macro_derive(WriteToTree)]
pub fn derive_write_to_tree(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_write_to_tree(input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_write_to_tree(input: DeriveInput) -> syn::Result<TokenStream> {
    let fields_named = require_named_struct(&input, "WriteToTree")?;
    reject_generics(&input, "WriteToTree")?;
    let fields = named_fields(fields_named)?;

    let name = &input.ident;
    let register_fields = write_register_fields_for_write_to_tree(&fields);
    let write_fields = write_row_fields_for_write_to_tree(&fields);

    Ok(quote!(
        impl oxyroot::WriteToTree for #name {
            fn to_branch_tree<'a>(
                it: impl IntoIterator<Item = #name, IntoIter: 'a>,
                tree: &mut oxyroot::WriterTree<'a>,
                branch_name: Option<&str>,
            ) -> oxyroot::Result<()>
            where
                Self: Sized + 'a,
            {
                let mut layout = Vec::new();
                <Self as oxyroot::WriteToTree>::register_row_branches(
                    tree,
                    branch_name,
                    &mut layout,
                )?;
                let mut it = it.into_iter();
                tree.add_row_writer(move |ctx| {
                    for row in &mut it {
                        let mut cursor = 0usize;
                        <Self as oxyroot::WriteToTree>::write_row(
                            &row,
                            &layout,
                            &mut cursor,
                            ctx,
                        )?;
                        ctx.record_entry();
                    }
                    Ok(())
                });
                Ok(())
            }

            fn register_row_branches<'a>(
                tree: &mut oxyroot::WriterTree<'a>,
                _branch_name: Option<&str>,
                layout: &mut Vec<usize>,
            ) -> oxyroot::Result<()>
            where
                Self: Sized + 'a,
            {
                #register_fields
                Ok(())
            }

            #[inline]
            fn write_row<'a>(
                &self,
                layout: &[usize],
                cursor: &mut usize,
                ctx: &mut oxyroot::RowWriteCtx<'a, '_, '_>,
            ) -> oxyroot::Result<()>
            where
                Self: Sized + 'a,
            {
                #write_fields
                Ok(())
            }
        }
    ))
}
