//! `#[daun::function]`: 함수와 같은 이름의 타입을 만들어 `daun::Function` 을 구현한다.
//! 함수와 타입은 이름 공간이 달라서 `use` 한 번으로 함께 들어온다.

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{FnArg, GenericArgument, ItemFn, Pat, PathArguments, ReturnType, Type};

use crate::attrs::docs;

pub fn expand(args: TokenStream, item: ItemFn) -> syn::Result<TokenStream> {
    let fail = |t: &dyn quote::ToTokens, m: &str| Err(syn::Error::new_spanned(t, m));
    if !args.is_empty() {
        return fail(&args, "#[daun::function] 에는 인자가 없습니다");
    }
    let sig = &item.sig;
    if !sig.generics.params.is_empty() {
        return fail(&sig.generics, "제네릭 함수는 쓸 수 없습니다");
    }
    if let Some(a) = &sig.asyncness {
        return fail(a, "async 함수는 쓸 수 없습니다");
    }
    if let Some(u) = &sig.unsafety {
        return fail(u, "unsafe 함수는 쓸 수 없습니다");
    }
    let mut names = Vec::new();
    let mut types = Vec::new();
    for a in &sig.inputs {
        let FnArg::Typed(a) = a else {
            return fail(a, "메서드는 쓸 수 없습니다");
        };
        names.push(match &*a.pat {
            Pat::Ident(p) => p.ident.unraw().to_string(),
            p => return fail(p, "인자는 이름으로 받아야 합니다"),
        });
        types.push(&*a.ty);
    }
    let ReturnType::Type(_, result) = &sig.output else {
        return fail(sig, "결과가 있어야 합니다");
    };
    let ident = &sig.ident;
    let name = ident.unraw().to_string();
    let vis = &item.vis;
    let about = docs(&item.attrs);
    let index = 0..types.len();
    let call = quote!(#ident(#(::daun::arg(args, #index, #names)?),*));
    let (output, call) = match ok_type(result) {
        Some(t) => (
            t,
            quote!(#call.map(::daun::Value::from).map_err(|e| ::std::string::ToString::to_string(&e))),
        ),
        None => (
            &**result,
            quote!(::core::result::Result::Ok(::daun::Value::from(#call))),
        ),
    };
    Ok(quote! {
        #item

        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #vis struct #ident {}

        impl ::daun::Function for #ident {
            const NAME: &'static str = #name;
            const DOCS: &'static str = #about;
            fn args() -> ::std::vec::Vec<::daun::Arg> {
                vec![#(::daun::Arg::of::<#types>(#names)),*]
            }
            fn result() -> ::daun::Shape {
                <#output as ::daun::Schema>::shape()
            }
            fn call(args: &[::daun::Value]) -> ::core::result::Result<::daun::Value, ::std::string::String> {
                #call
            }
        }
    })
}

/// `Result<T, E>` 의 `T`
fn ok_type(t: &Type) -> Option<&Type> {
    let Type::Path(p) = t else {
        return None;
    };
    let last = p.path.segments.last()?;
    let PathArguments::AngleBracketed(a) = &last.arguments else {
        return None;
    };
    match a.args.first()? {
        GenericArgument::Type(t) if last.ident == "Result" => Some(t),
        _ => None,
    }
}
