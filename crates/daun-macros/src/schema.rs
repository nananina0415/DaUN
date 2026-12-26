//! `derive(Schema)`: 구조체와 열거형을 `Deserialize` 가 받는 모양대로 옮긴다.

use proc_macro2::TokenStream;
use quote::{quote, ToTokens};
use syn::ext::IdentExt;
use syn::{parse_quote, Data, DeriveInput, Field, Fields, GenericParam};

use crate::attrs::{docs, Attrs, Case};

pub fn derive(mut input: DeriveInput) -> syn::Result<TokenStream> {
    let attrs = Attrs::read(&input.attrs)?;
    attrs.known()?;
    let mut about = docs(&input.attrs);
    let shape = match (&attrs.schema, &input.data) {
        (Some(s), _) => quote!(::daun::Shape::text(#s)),
        (None, Data::Struct(d)) => body(&d.fields, &attrs, attrs.rename_all, None)?,
        (None, Data::Enum(d)) => {
            let mut all = Vec::new();
            let mut words = Vec::new();
            for v in &d.variants {
                let own = Attrs::read(&v.attrs)?;
                own.known()?;
                if own.skip {
                    continue;
                }
                let name = own.rename.clone().unwrap_or_else(|| {
                    let n = v.ident.unraw().to_string();
                    attrs.rename_all.map_or(n.clone(), |c| c.variant(&n))
                });
                let inner = Attrs {
                    deny_unknown: attrs.deny_unknown,
                    ..Attrs::default()
                };
                let case = own.rename_all.or(attrs.rename_all_fields);
                let about = docs(&v.attrs);
                all.push(if let Some(s) = &own.schema {
                    quote!(::daun::Shape::text(#s))
                } else if attrs.untagged {
                    body(&v.fields, &inner, case, None)?
                } else if let Some(tag) = &attrs.tag {
                    if matches!(v.fields, Fields::Unnamed(_)) {
                        return Err(syn::Error::new_spanned(
                            v,
                            "tag 를 쓰는 열거형에서는 필드 이름이 있는 variant 만 됩니다. #[daun(schema = \"…\")] 로 적습니다",
                        ));
                    }
                    body(&v.fields, &inner, case, Some((tag, &name)))?
                } else if matches!(v.fields, Fields::Unit) {
                    if !about.is_empty() {
                        words.push(format!("- \"{name}\": {}", about.replace('\n', " ")));
                    }
                    quote!(::daun::Shape::word(#name))
                } else {
                    let content = body(&v.fields, &inner, case, None)?;
                    quote!(::daun::Shape::map(
                        vec![::daun::Field::new(#name, #about, false, #content)],
                        false,
                    ))
                });
            }
            // 값마다 적은 설명은 타입의 설명에 목록으로 잇는다
            if !words.is_empty() {
                if !about.is_empty() {
                    about.push('\n');
                }
                about.push_str(&words.join("\n"));
            }
            quote!(::daun::Shape::one_of(vec![#(#all),*]))
        }
        (None, Data::Union(_)) => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "union 은 지원하지 않습니다",
            ))
        }
    };
    if attrs.schema.is_none() {
        for p in &mut input.generics.params {
            if let GenericParam::Type(t) = p {
                t.bounds.push(parse_quote!(::daun::Schema));
            }
        }
    }
    let name = &input.ident;
    let short = name.unraw().to_string();
    let (imp, ty, wher) = input.generics.split_for_impl();
    Ok(quote! {
        #[automatically_derived]
        impl #imp ::daun::Schema for #name #ty #wher {
            fn shape() -> ::daun::Shape {
                ::daun::Shape::named(::core::any::type_name::<Self>(), #short, #about, || #shape)
            }
            fn docs() -> ::std::string::String {
                ::std::string::String::from(#about)
            }
        }
    })
}

/// 필드들의 모양. `tag` 는 함께 적는 `이름: "값"`.
fn body(
    fields: &Fields,
    attrs: &Attrs,
    case: Option<Case>,
    tag: Option<(&str, &str)>,
) -> syn::Result<TokenStream> {
    let mut out: Vec<TokenStream> = tag
        .iter()
        .map(|(k, v)| quote!(::daun::Field::new(#k, "", false, ::daun::Shape::word(#v))))
        .collect();
    match fields {
        Fields::Unit if tag.is_none() => return Ok(quote!(::daun::Shape::text("null"))),
        Fields::Unit => {}
        Fields::Unnamed(u) => {
            let all: Vec<TokenStream> = u
                .unnamed
                .iter()
                .map(|f| shape(f, &Attrs::read(&f.attrs)?))
                .collect::<syn::Result<_>>()?;
            return Ok(match &all[..] {
                [one] => one.clone(),
                _ => quote!(::daun::Shape::list(::daun::Shape::one_of(vec![#(#all),*]))),
            });
        }
        Fields::Named(n) => {
            for f in &n.named {
                let own = Attrs::read(&f.attrs)?;
                if own.skip {
                    continue;
                }
                let content = shape(f, &own)?;
                if attrs.transparent {
                    return Ok(content);
                }
                let ident = f
                    .ident
                    .as_ref()
                    .expect("이름 있는 필드")
                    .unraw()
                    .to_string();
                let name = own
                    .rename
                    .clone()
                    .unwrap_or_else(|| case.map_or(ident.clone(), |c| c.field(&ident)));
                let ty = &f.ty;
                let own_docs = docs(&f.attrs);
                // 모양을 직접 적은 필드의 타입에는 Schema 가 없을 수 있다
                let about = quote!(#own_docs);
                let option = if own.schema.is_some() {
                    quote!(false)
                } else {
                    quote!(<#ty as ::daun::Schema>::optional())
                };
                let optional = own.default || attrs.default;
                out.push(quote!(::daun::Field::new(#name, #about, #optional || #option, #content)));
            }
        }
    }
    let open = !attrs.deny_unknown;
    Ok(quote!(::daun::Shape::map(vec![#(#out),*], #open)))
}

fn shape(f: &Field, own: &Attrs) -> syn::Result<TokenStream> {
    own.known()?;
    Ok(match &own.schema {
        Some(s) => quote!(::daun::Shape::text(#s)),
        None => {
            let ty = f.ty.to_token_stream();
            quote!(<#ty as ::daun::Schema>::shape())
        }
    })
}
