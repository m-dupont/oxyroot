use super::analysis::{
    FieldKind, analyze_field_type, nested_info_tokens, type_to_string, vec_elem, vec_element_info,
    vec_meta_custom_tokens, vec_meta_tokens, vec_write_stmt,
};
use super::{FieldOpts, StructOpts};
use darling::FromDeriveInput;
use darling::ast;
use quote::quote;
use syn::{Data, DeriveInput, Fields};

/// Generate the `#[derive(Marshaler)]` impl for a flat struct.
pub(crate) fn derive_marshaller(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    let opts = match StructOpts::from_derive_input(&input) {
        Ok(o) => o,
        Err(e) => return syn::Error::from(e).to_compile_error().into(),
    };

    let name = &input.ident;

    if !input.generics.params.is_empty() {
        return syn::Error::new_spanned(
            &input.generics,
            "generic structs are not supported by #[derive(Marshaler)]",
        )
        .to_compile_error()
        .into();
    }

    // darling rejects unions at parse time (`Data::try_from` errors with
    // "Unions are not supported"), so `opts.data` is either a struct or an
    // enum here. The `FieldOpts` carry the parsed `#[oxyroot(...)]` options;
    // the original `syn::Field`s (from `input.data`) carry the type and the
    // spans, so iterate the original fields in parallel.
    let field_opts: Vec<FieldOpts> = match &opts.data {
        ast::Data::Struct(s) => {
            if s.is_tuple() {
                return syn::Error::new_spanned(
                    &input,
                    "tuple structs are not supported by #[derive(Marshaler)]",
                )
                .to_compile_error()
                .into();
            }
            if s.is_unit() {
                return syn::Error::new_spanned(
                    &input,
                    "unit structs are not supported by #[derive(Marshaler)]",
                )
                .to_compile_error()
                .into();
            }
            s.fields.to_vec()
        }
        ast::Data::Enum(_) => {
            return syn::Error::new_spanned(
                &input,
                "enums are not supported by #[derive(Marshaler)]",
            )
            .to_compile_error()
            .into();
        }
    };

    let syn_fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(named) => named.named.clone(),
            _ => {
                return syn::Error::new_spanned(
                    &input,
                    "tuple structs are not supported by #[derive(Marshaler)]",
                )
                .to_compile_error()
                .into();
            }
        },
        _ => {
            return syn::Error::new_spanned(
                &input,
                "enums and unions are not supported by #[derive(Marshaler)]",
            )
            .to_compile_error()
            .into();
        }
    };

    let class_name = opts.class_name.clone().unwrap_or_else(|| name.to_string());

    let mut field_descs = Vec::new();
    let mut marshal_stmts = Vec::new();
    // One `match` arm per field for the generated `marshal_field` (Lot 7a
    // split writing): each arm reuses the EXACT per-field `marshal_stmts`
    // generated for `marshal`, so concatenating `marshal_field(0..N)` is
    // byte-identical to `marshal`.
    let mut marshal_field_arms = Vec::new();
    // One `match` arm per NESTED struct field for the generated
    // `marshal_field_path` (Lot 7c-1 recursive split writing): a deeper path
    // `[idx, rest @ ..]` dispatches recursively into the nested struct field
    // at declaration index `idx`, calling its own generated
    // `marshal_field_path` with the remaining path. The single-element
    // `[index]` arm is emitted FIRST in the generated match (see below), so a
    // 1-element path `&[idx]` marshals an unsplit nested-struct leaf through
    // `marshal_field` and `rest` is guaranteed non-empty here.
    let mut marshal_field_path_arms = Vec::new();
    // One `match` arm per `Vec<Inner>` field for the generated
    // `marshal_vec_len` (Lot 7c-2 split `Vec<Inner>` writing): the `kSTLNode`
    // column payload is the bare big-endian `i32` element count of the
    // field. Emitted FIRST, before the recursive nested-struct arms, so a
    // 1-element path `&[idx]` addresses the `Vec<Inner>` field itself.
    let mut marshal_vec_len_arms = Vec::new();
    // One `match` arm per `Vec<Inner>` field for the generated
    // `marshal_vec_element_field` (Lot 7c-2): a 1-element path delegates the
    // column to the ELEMENT type's own generated `marshal_slice_field`.
    let mut marshal_vec_elem_arms = Vec::new();
    // One `match` arm per splittable element field for the generated
    // `marshal_slice_field` (Lot 7c-2): the columnar payload of one `Inner`
    // field across a whole entry's vector. Only primitive scalars,
    // `[T; N]` of primitives and `String` fields are splittable; every other
    // kind falls through to the `Err` catch-all.
    let mut marshal_slice_field_arms = Vec::new();

    for (field, fo) in syn_fields.iter().zip(field_opts.iter()) {
        let ident = field.ident.as_ref().expect("named field").clone();
        let root_name = fo.rename.clone().unwrap_or_else(|| ident.to_string());

        let info = match analyze_field_type(&field.ty) {
            Ok(Some(Ok(k))) => k,
            Ok(Some(Err(msg))) => {
                return syn::Error::new_spanned(field, msg)
                    .to_compile_error()
                    .into();
            }
            Ok(None) => {
                return syn::Error::new_spanned(
                    field,
                    format!(
                        "field `{ident}` has a type that is not supported by \
                         #[derive(Marshaler)] (supported: primitives i8..u64, f32, f64, \
                         bool, String, 1D fixed-size arrays [T; N] of those primitives, \
                         1D Vec<T> of those primitives or String, and nested custom \
                         struct fields whose type implements oxyroot::Marshaler)"
                    ),
                )
                .to_compile_error()
                .into();
            }
            Err(msg) => {
                return syn::Error::new_spanned(field, msg)
                    .to_compile_error()
                    .into();
            }
        };

        match &info {
            FieldKind::Scalar(root_type) => {
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: #root_type,
                        array_len: None,
                        vec: None,
                        nested: None,
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::Marshaler::marshal(&self.#ident, w)?;
                });
            }
            FieldKind::String => {
                // `std::string` member: the TStreamerSTLstring framing
                // (`WBuffer::write_stl_string_member`), not the standalone
                // `TLeafC` format produced by `String::marshal`.
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "string",
                        array_len: None,
                        vec: None,
                        nested: None,
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_stl_string_member(w, &self.#ident)?;
                });
            }
            FieldKind::Array(root_type, n) => {
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: #root_type,
                        array_len: Some(#n),
                        vec: None,
                        nested: None,
                    }
                });
                marshal_stmts.push(quote! {
                    for item in self.#ident.iter() {
                        oxyroot::Marshaler::marshal(item, w)?;
                    }
                });
            }
            FieldKind::Vec(ty) => {
                // 1D `Vec<T>` member: the ROOT 6.40.06 in-struct vector
                // framing (`WBuffer::write_stl_vec_*`), NOT the standalone
                // `Vec<T>::marshal` format (bare i32 count + elements).
                let s = type_to_string(ty);
                let elem = vec_elem(&s).expect("elem validated by analyze_field_type");
                let vec_meta = vec_meta_tokens(elem);
                // `root_type` is unused for a Vec field (the streamer
                // element is a `TStreamerSTL` whose `fTypeName` is built
                // from the `vec` metadata as `vector<{root_type}>`), but
                // `StructField` requires it: the canonical element spelling
                // keeps the descriptor self-describing.
                let root_type = vec_element_info(elem)
                    .map(|(root_type, _, _)| root_type)
                    .expect("elem validated by analyze_field_type");
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: #root_type,
                        array_len: None,
                        vec: Some(#vec_meta),
                        nested: None,
                    }
                });
                marshal_stmts.push(vec_write_stmt(&ident, elem));
            }
            FieldKind::Nested(ty) => {
                // Nested custom struct member (Lot 6a): the ROOT class name
                // and the field descriptors of the nested type are resolved
                // from its `Marshaler` impl at runtime and leaked once into
                // `&'static` descriptors (the `TStreamerInfo` records are
                // generated once per branch, so the one-time leak is
                // bounded and intentional). The per-entry payload uses the
                // ROOT `WriteClassBuffer` framing (`WBuffer::
                // write_struct_nested_member`), NOT the bare member
                // sequence of a top-level struct entry.
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "",
                        array_len: None,
                        vec: None,
                        nested: Some({
                            let class_name: &'static str =
                                Box::leak(<#ty as oxyroot::Marshaler>::class_name().into_boxed_str());
                            let fields: &'static [oxyroot::StructField] = Box::leak(
                                match <#ty as oxyroot::Marshaler>::kind() {
                                    oxyroot::MarshallerKind::Struct { fields } => fields,
                                    _ => panic!(
                                        "field `{}`: nested type `{}` must be a struct \
                                         (#[derive(Marshaler)] or a manual impl with \
                                         MarshallerKind::Struct)",
                                        #root_name,
                                        <#ty as oxyroot::Marshaler>::class_name()
                                    ),
                                }
                                .into_boxed_slice()
                            );
                            oxyroot::NestedStructInfo { class_name, fields }
                        }),
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_struct_nested_member(w, &self.#ident)?;
                });
                // Recursive split-writing arm (Lot 7c-1): a deeper path
                // `[idx, rest @ ..]` dispatches into the nested struct field
                // and calls ITS generated `marshal_field_path` with `rest`.
                let field_idx = marshal_field_arms.len();
                marshal_field_path_arms.push(quote! {
                    [#field_idx, rest @ ..] => {
                        oxyroot::Marshaler::marshal_field_path(&self.#ident, rest, w)
                    }
                });
            }
            FieldKind::NestedArray(ty, n) => {
                // `[Inner; N]` field (Lot 6b): one ARRAY `TStreamerObjectAny`
                // streamer element (`fType` = `kOffsetL + kAny` = 82,
                // `fArrayLength = N`, `fSize = N * sizeof(Inner)`) and N
                // consecutive ROOT `WriteClassBuffer` per-entry frames
                // (`WBuffer::write_struct_nested_array_member`), with no
                // outer array frame. The nested type's ROOT class name is
                // resolved at runtime (honouring `#[oxyroot(class_name)]`)
                // and the field descriptors are leaked once into `&'static`
                // descriptors (bounded, intentional one-time leak: the
                // `TStreamerInfo` records are generated once per branch).
                let nested = nested_info_tokens(ty, &root_name);
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "",
                        array_len: Some(#n),
                        vec: None,
                        nested: Some(#nested),
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_struct_nested_array_member(w, &self.#ident[..])?;
                });
            }
            FieldKind::VecNested(ty) => {
                // `Vec<Inner>` field (Lot 6b): one `TStreamerSTL` streamer
                // element (`vector<Inner>`, `fCtype` = 61 `kObject`, ROOT
                // title `" (Inner)"`) and the object-wise per-element
                // framing (`WBuffer::write_struct_vec_nested_member`): each
                // element is a full `[masked u32 count][i16 class version]
                // [member sequence]` frame. The field carries BOTH `vec` and
                // `nested` descriptors (the streamer builder dispatches on
                // the triple explicitly, the `vec` arm wins), so the nested
                // type's own `TStreamerInfo` record is registered too. The
                // ROOT class name is resolved at runtime (honouring
                // `#[oxyroot(class_name)]`) and the descriptors are leaked
                // once into `&'static` (bounded, intentional one-time leak).
                let vec_meta = vec_meta_custom_tokens(ty);
                let nested = nested_info_tokens(ty, &root_name);
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "",
                        array_len: None,
                        vec: Some(#vec_meta),
                        nested: Some(#nested),
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_struct_vec_nested_member(w, &self.#ident[..])?;
                });
            }
        }

        // `marshal_field` arm (Lot 7a): the SAME per-field statements as the
        // `marshal` body, wrapped in a byte-count bracket. Taken from the
        // field's own statement (the last element pushed above), NOT from the
        // accumulated `marshal_stmts` (which include every earlier field).
        let idx = marshal_field_arms.len();
        let field_stmt = marshal_stmts.last().expect("field stmt pushed").clone();
        marshal_field_arms.push(quote! {
            #idx => {
                let beg = w.pos();
                #field_stmt
                Ok(w.pos() - beg)
            }
        });

        let is_nested_field = matches!(info, FieldKind::Nested(_));
        // Lot 7c-2 split `Vec<Inner>` arms.
        //
        // `marshal_vec_len` / `marshal_vec_element_field` arms: ONLY this
        // struct's own `Vec<Inner>` field contributes a 1-element path arm
        // (`[#idx]`), and every nested struct field contributes a recursive
        // `[idx, rest @ ..]` arm. The single-element arms are emitted FIRST
        // in the generated match, so a deeper path always lands on a
        // recursive arm and `rest` is guaranteed non-empty.
        //
        // `marshal_slice_field` arms: ONLY the element-field kinds ROOT can
        // split inside a `kSTLMemberNode` column contribute an arm — a
        // primitive scalar, a `[T; N]` of primitives and a `String`. A
        // nested struct, `[Inner; N]` or `Vec<T>` element field is NOT
        // splittable (ROOT writes such an element as an opaque object), so it
        // falls through to the `Err` catch-all below rather than emitting
        // unverified wire bytes.
        if let FieldKind::VecNested(inner_ty) = &info {
            let field_idx = idx;
            marshal_vec_len_arms.push(quote! {
                [#field_idx] => {
                    let (count, written) = w.write_stl_vec_len(self.#ident.len())?;
                    Ok((count, written))
                }
            });
            marshal_vec_elem_arms.push(quote! {
                [#field_idx] => {
                    <#inner_ty as oxyroot::Marshaler>::marshal_slice_field(
                        &self.#ident,
                        elem_idx,
                        w,
                    )
                }
            });
        }
        if is_nested_field {
            let field_idx = idx;
            marshal_vec_len_arms.push(quote! {
                [#field_idx, rest @ ..] => {
                    oxyroot::Marshaler::marshal_vec_len(&self.#ident, rest, w)
                }
            });
            marshal_vec_elem_arms.push(quote! {
                [#field_idx, rest @ ..] => {
                    oxyroot::Marshaler::marshal_vec_element_field(&self.#ident, rest, elem_idx, w)
                }
            });
        }
        match &info {
            // A primitive scalar column: `n` concatenated big-endian values,
            // and ZERO bytes when the vector is empty (ROOT writes no header
            // for a primitive `kSTLMemberNode` column). `slice` holds the
            // `Inner` elements, so field `#field_idx` of each element is
            // marshaled through the element's own `marshal_field`.
            FieldKind::Scalar(_) => {
                let field_idx = idx;
                marshal_slice_field_arms.push(quote! {
                    #field_idx => {
                        let mut total: i64 = 0;
                        for item in slice {
                            total += oxyroot::Marshaler::marshal_field(
                                item,
                                #field_idx,
                                w,
                            )?;
                        }
                        Ok(total)
                    }
                });
            }
            // A `[T; N]` of primitives column: `n` concatenated `N`-element
            // blocks, ZERO bytes when empty (same rule as a scalar column).
            // The element's `marshal_field(#field_idx)` already writes the
            // whole fixed-size array, so the column is its concatenation.
            FieldKind::Array(_, _) => {
                let field_idx = idx;
                marshal_slice_field_arms.push(quote! {
                    #field_idx => {
                        let mut total: i64 = 0;
                        for item in slice {
                            total += oxyroot::Marshaler::marshal_field(
                                item,
                                #field_idx,
                                w,
                            )?;
                        }
                        Ok(total)
                    }
                });
            }
            // A `String` column: ONE `TStreamerSTLstring` header for the
            // whole column plus `n` bare `TString`s, ALWAYS written (even for
            // an empty vector), because ROOT's read path unconditionally
            // reads the header for the column.
            FieldKind::String => {
                let field_idx = idx;
                marshal_slice_field_arms.push(quote! {
                    #field_idx => {
                        w.write_stl_member_strings(
                            slice.iter().map(|item| item.#ident.as_str()),
                        )
                    }
                });
            }
            _ => {}
        }
    }

    let n_fields = marshal_field_arms.len();

    let expanded = quote! {
        impl oxyroot::Marshaler for #name {
            fn marshal(&self, w: &mut oxyroot::WBuffer) -> oxyroot::MarshallerResult<i64> {
                let beg = w.pos();
                #(#marshal_stmts)*
                Ok(w.pos() - beg)
            }

            fn marshal_field(
                &self,
                index: usize,
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match index {
                    #(#marshal_field_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{} has no field #{} (only {} fields)",
                        #class_name,
                        index,
                        #n_fields
                    ))),
                }
            }

            fn marshal_field_path(
                &self,
                path: &[usize],
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match path {
                    // Single-element path FIRST (Lot 7c-1): marshals ANY
                    // field — including an unsplit nested-struct leaf — via
                    // the per-field `marshal_field`, and guarantees `rest`
                    // is non-empty for the recursive arms below.
                    [index] => self.marshal_field(*index, w),
                    #(#marshal_field_path_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: unsupported field path {:?} \
                         (nested field paths must descend through a nested \
                         struct field)",
                        #class_name,
                        path
                    ))),
                }
            }

            fn kind() -> oxyroot::MarshallerKind {
                oxyroot::MarshallerKind::Struct {
                    fields: vec![
                        #(#field_descs),*
                    ],
                }
            }

            /// Lot 7c-2: the `kSTLNode` element-count column of a split
            /// `Vec<Inner>` field, addressed by a 0-based declaration index
            /// path. A single-element path writes this struct's own
            /// `Vec<Inner>` field count; a deeper path descends recursively
            /// into a nested struct field (the single-element arms are matched
            /// FIRST, so `rest` is non-empty for every deeper arm).
            fn marshal_vec_len(
                &self,
                path: &[usize],
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<(usize, i64)> {
                match path {
                    #(#marshal_vec_len_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: unsupported split Vec<Inner> length path {:?} \
                         (paths must address a `Vec<Inner>` field, at top level or \
                         through a nested struct field)",
                        #class_name,
                        path
                    ))),
                }
            }

            /// Lot 7c-2: one columnar `kSTLMemberNode` field of a split
            /// `Vec<Inner>`. `vec_path` addresses the `Vec<Inner>` field (with
            /// the same recursion rules as
            /// [`marshal_vec_len`](oxyroot::Marshaler::marshal_vec_len)) and
            /// `elem_idx` is the 0-based declaration index of the ELEMENT
            /// field whose column is written; a single-element path delegates
            /// to the element type's `marshal_slice_field`.
            fn marshal_vec_element_field(
                &self,
                vec_path: &[usize],
                elem_idx: usize,
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match vec_path {
                    #(#marshal_vec_elem_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: unsupported split Vec<Inner> element path \
                         {:?}[{}] (paths must address a `Vec<Inner>` field, at \
                         top level or through a nested struct field)",
                        #class_name,
                        vec_path,
                        elem_idx
                    ))),
                }
            }

            /// Lot 7c-2: the `kSTLMemberNode` column of ONE element field of
            /// this element type, across a whole entry's vector. Only the
            /// kinds ROOT splits inside a member node contribute an arm —
            /// primitive scalars and `[T; N]` of primitives write their
            /// concatenated values (ZERO bytes for an empty vector), and
            /// `String` writes one `TStreamerSTLstring` header plus the
            /// `n` bare `TString`s (always, even for an empty vector). Any
            /// other element field kind (nested struct, `[Inner; N]`,
            /// `Vec<T>`) is rejected rather than emitting unverified bytes.
            fn marshal_slice_field(
                slice: &[Self],
                field_idx: usize,
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match field_idx {
                    #(#marshal_slice_field_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: field #{} is not splittable as a `kSTLMemberNode` \
                         column (only primitive scalars, `[T; N]` of primitives and \
                         `String` element fields are supported)",
                        #class_name,
                        field_idx
                    ))),
                }
            }

            fn class_name() -> String {
                #class_name.to_string()
            }

            fn root_code() -> String {
                #class_name.to_string()
            }
        }
    };

    expanded.into()
}
