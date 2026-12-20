use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Attribute, Data, DeriveInput, Fields, GenericArgument, PathArguments, Type, parse_macro_input,
};

#[derive(Default)]
struct ContainerAttrs {
    rename_all: Option<String>,
    tag: Option<String>,
    content: Option<String>,
}

#[derive(Default)]
struct VariantAttrs {
    rename: Option<String>,
}

#[derive(Default)]
struct FieldAttrs {
    rename: Option<String>,
    has_serde_default: bool,
    skip_if_none: bool,
    ts_optional: bool,
    ts_optional_nullable: bool,
    ts_nullable: bool,
    ts_required: bool,
}

/// Derive `crate::ts_export::TsType` and `crate::ts_export::TsExport` directly from
/// Rust structs/enums and their `#[serde(...)]` attributes.
#[proc_macro_derive(TsExport, attributes(ts))]
pub fn derive_ts_export(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_ts_export(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_ts_export(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let ident = &input.ident;
    let name_str = ident.to_string();
    let container = parse_container_attrs(&input.attrs)?;

    let decl_body = match &input.data {
        Data::Struct(data_struct) => expand_struct(&name_str, &data_struct.fields, &container)?,
        Data::Enum(data_enum) => expand_enum(&name_str, data_enum, &container)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                ident,
                "TsExport does not support unions",
            ));
        }
    };

    Ok(quote! {
        impl crate::ts_export::TsType for #ident {
            fn ts_type() -> String {
                #name_str.to_owned()
            }
        }

        impl crate::ts_export::TsExport for #ident {
            fn ts_name() -> &'static str {
                #name_str
            }

            fn ts_decl() -> String {
                #decl_body
            }
        }
    })
}

fn expand_struct(
    struct_name: &str,
    fields: &Fields,
    container: &ContainerAttrs,
) -> syn::Result<TokenStream2> {
    let Fields::Named(named) = fields else {
        return Err(syn::Error::new_spanned(
            fields,
            "TsExport only supports structs with named fields",
        ));
    };

    let is_params = struct_name.ends_with("Params");
    let mut field_stmts = Vec::new();
    for field in &named.named {
        let Some(f_ident) = &field.ident else {
            continue;
        };
        let fattrs = parse_field_attrs(&field.attrs)?;
        let raw_name = f_ident.to_string();
        let json_name = fattrs
            .rename
            .clone()
            .unwrap_or_else(|| apply_rename_all(&raw_name, container.rename_all.as_deref()));
        let field_stmt = render_struct_field(&json_name, &field.ty, &fattrs, is_params);
        field_stmts.push(field_stmt);
    }

    Ok(quote! {
        let mut out = String::new();
        out.push_str("export interface ");
        out.push_str(#struct_name);
        out.push_str(" {\n");
        #(#field_stmts)*
        out.push_str("}");
        out
    })
}

fn render_struct_field(
    json_name: &str,
    ty: &Type,
    attrs: &FieldAttrs,
    is_params: bool,
) -> TokenStream2 {
    if let Some(inner) = unwrap_option_type(ty) {
        if attrs.ts_optional {
            return quote! {
                out.push_str("  ");
                out.push_str(#json_name);
                out.push_str("?: ");
                out.push_str(&<#inner as crate::ts_export::TsType>::ts_type());
                out.push_str(";\n");
            };
        }
        if attrs.ts_optional_nullable {
            return quote! {
                out.push_str("  ");
                out.push_str(#json_name);
                out.push_str("?: ");
                out.push_str(&<#inner as crate::ts_export::TsType>::ts_type());
                out.push_str(" | null;\n");
            };
        }
        if attrs.ts_nullable {
            return quote! {
                out.push_str("  ");
                out.push_str(#json_name);
                out.push_str(": ");
                out.push_str(&<#inner as crate::ts_export::TsType>::ts_type());
                out.push_str(" | null;\n");
            };
        }
        if attrs.skip_if_none {
            return quote! {
                out.push_str("  ");
                out.push_str(#json_name);
                out.push_str("?: ");
                out.push_str(&<#inner as crate::ts_export::TsType>::ts_type());
                out.push_str(";\n");
            };
        }
        if attrs.has_serde_default {
            return quote! {
                out.push_str("  ");
                out.push_str(#json_name);
                out.push_str("?: ");
                out.push_str(&<#inner as crate::ts_export::TsType>::ts_type());
                out.push_str(" | null;\n");
            };
        }
        return quote! {
            out.push_str("  ");
            out.push_str(#json_name);
            out.push_str(": ");
            out.push_str(&<#inner as crate::ts_export::TsType>::ts_type());
            out.push_str(" | null;\n");
        };
    }

    let is_opt = attrs.ts_optional || (!attrs.ts_required && is_params && attrs.has_serde_default);
    let sep = if is_opt { "?: " } else { ": " };
    quote! {
        out.push_str("  ");
        out.push_str(#json_name);
        out.push_str(#sep);
        out.push_str(&<#ty as crate::ts_export::TsType>::ts_type());
        out.push_str(";\n");
    }
}

fn expand_enum(
    enum_name: &str,
    data_enum: &syn::DataEnum,
    container: &ContainerAttrs,
) -> syn::Result<TokenStream2> {
    let mut variant_exprs = Vec::new();
    for variant in &data_enum.variants {
        let vattrs = parse_variant_attrs(&variant.attrs)?;
        let raw_name = variant.ident.to_string();
        let json_name = vattrs
            .rename
            .unwrap_or_else(|| apply_rename_all(&raw_name, container.rename_all.as_deref()));

        let expr = match (&container.tag, &container.content, &variant.fields) {
            // Adjacently tagged: #[serde(tag = "event", content = "data")]
            (Some(tag), Some(content), Fields::Unnamed(unnamed)) if unnamed.unnamed.len() == 1 => {
                let inner_ty = &unnamed.unnamed[0].ty;
                quote! {
                    format!(
                        "{{ {}: \"{}\"; {}: {} }}",
                        #tag,
                        #json_name,
                        #content,
                        <#inner_ty as crate::ts_export::TsType>::ts_type()
                    )
                }
            }
            // Internally tagged unit variant: #[serde(tag = "kind")]
            (Some(tag), None, Fields::Unit) => {
                quote! {
                    format!("{{ {}: \"{}\" }}", #tag, #json_name)
                }
            }
            // Internally tagged struct variant: #[serde(tag = "kind")]
            (Some(tag), None, Fields::Named(named)) => {
                let mut parts = Vec::new();
                for field in &named.named {
                    let Some(f_ident) = &field.ident else {
                        continue;
                    };
                    let fattrs = parse_field_attrs(&field.attrs)?;
                    let fname = fattrs.rename.unwrap_or_else(|| f_ident.to_string());
                    let fty = &field.ty;
                    if let Some(inner) = unwrap_option_type(fty) {
                        if fattrs.ts_optional || fattrs.skip_if_none {
                            parts.push(quote! {
                                format!("{}?: {}", #fname, <#inner as crate::ts_export::TsType>::ts_type())
                            });
                        } else if fattrs.has_serde_default || fattrs.ts_optional_nullable {
                            parts.push(quote! {
                                format!("{}?: {} | null", #fname, <#inner as crate::ts_export::TsType>::ts_type())
                            });
                        } else {
                            parts.push(quote! {
                                format!("{}: {} | null", #fname, <#inner as crate::ts_export::TsType>::ts_type())
                            });
                        }
                    } else {
                        parts.push(quote! {
                            format!("{}: {}", #fname, <#fty as crate::ts_export::TsType>::ts_type())
                        });
                    }
                }
                quote! {
                    {
                        let mut fields: Vec<String> = vec![format!("{}: \"{}\"", #tag, #json_name)];
                        #(fields.push(#parts);)*
                        format!("{{ {} }}", fields.join("; "))
                    }
                }
            }
            // Plain string unit enum
            (None, None, Fields::Unit) => {
                quote! { format!("\"{}\"", #json_name) }
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    variant,
                    "TsExport unsupported enum variant representation",
                ));
            }
        };
        variant_exprs.push(expr);
    }

    Ok(quote! {
        let variants: Vec<String> = vec![#(#variant_exprs),*];
        if variants.len() <= 4 && variants.iter().all(|v| !v.starts_with('{')) {
            format!("export type {} = {};", #enum_name, variants.join(" | "))
        } else {
            let mut out = format!("export type {} =\n", #enum_name);
            for v in variants {
                out.push_str("  | ");
                out.push_str(&v);
                out.push('\n');
            }
            out.push(';');
            out
        }
    })
}

fn unwrap_option_type(ty: &Type) -> Option<&Type> {
    let Type::Path(tp) = ty else {
        return None;
    };
    let last = tp.path.segments.last()?;
    if last.ident != "Option" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    let GenericArgument::Type(inner) = args.args.first()? else {
        return None;
    };
    Some(inner)
}

fn parse_container_attrs(attrs: &[Attribute]) -> syn::Result<ContainerAttrs> {
    let mut out = ContainerAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename_all") {
                let s: syn::LitStr = meta.value()?.parse()?;
                out.rename_all = Some(s.value());
            } else if meta.path.is_ident("tag") {
                let s: syn::LitStr = meta.value()?.parse()?;
                out.tag = Some(s.value());
            } else if meta.path.is_ident("content") {
                let s: syn::LitStr = meta.value()?.parse()?;
                out.content = Some(s.value());
            } else if meta.input.peek(syn::Token![=]) {
                let _v: syn::Expr = meta.value()?.parse()?;
            }
            Ok(())
        })?;
    }
    Ok(out)
}

fn parse_variant_attrs(attrs: &[Attribute]) -> syn::Result<VariantAttrs> {
    let mut out = VariantAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                let s: syn::LitStr = meta.value()?.parse()?;
                out.rename = Some(s.value());
            } else if meta.input.peek(syn::Token![=]) {
                let _v: syn::Expr = meta.value()?.parse()?;
            }
            Ok(())
        })?;
    }
    Ok(out)
}

fn parse_field_attrs(attrs: &[Attribute]) -> syn::Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") {
                    let s: syn::LitStr = meta.value()?.parse()?;
                    out.rename = Some(s.value());
                } else if meta.path.is_ident("default") {
                    out.has_serde_default = true;
                    if meta.input.peek(syn::Token![=]) {
                        let _v: syn::LitStr = meta.value()?.parse()?;
                    }
                } else if meta.path.is_ident("skip_serializing_if") {
                    let s: syn::LitStr = meta.value()?.parse()?;
                    if s.value() == "Option::is_none" {
                        out.skip_if_none = true;
                    }
                } else if meta.input.peek(syn::Token![=]) {
                    let _v: syn::Expr = meta.value()?.parse()?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("ts") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("optional") {
                    out.ts_optional = true;
                } else if meta.path.is_ident("optional_nullable") {
                    out.ts_optional_nullable = true;
                } else if meta.path.is_ident("nullable") {
                    out.ts_nullable = true;
                } else if meta.path.is_ident("required") {
                    out.ts_required = true;
                } else {
                    return Err(meta.error("unknown #[ts(...)] attribute"));
                }
                Ok(())
            })?;
        }
    }
    Ok(out)
}

/// Exact replica of `serde_derive_internals::case::RenameRule` for snake_case / SCREAMING_SNAKE_CASE.
fn apply_rename_all(ident: &str, rule: Option<&str>) -> String {
    match rule {
        Some("snake_case") => to_snake_case(ident),
        Some("SCREAMING_SNAKE_CASE") => to_snake_case(ident).to_ascii_uppercase(),
        _ => ident.to_owned(),
    }
}

fn to_snake_case(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len() + 4);
    for (i, ch) in ident.char_indices() {
        if i > 0 && ch.is_uppercase() {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}
