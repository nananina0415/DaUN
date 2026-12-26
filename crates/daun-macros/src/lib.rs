//! `daun` 의 매크로. 직접 쓰지 않고 `daun` 의 `derive` 기능으로 쓴다: `daun::Schema`, `daun::function`.

mod attrs;
mod function;
mod schema;

use proc_macro::TokenStream;

/// 타입의 모양을 DaUN 스키마로 만든다 (`daun::Schema` 구현).
///
/// `///` 주석은 설명이 되고, serde 속성은 `Deserialize` 가 받는 모양대로 읽는다.
/// 변환을 직접 짠 타입이나 필드에는 `#[daun(schema = "int | \"fill\"")]` 로 모양을 적는다.
#[proc_macro_derive(Schema, attributes(daun, serde))]
pub fn derive_schema(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);
    schema::derive(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 함수를 DaUN 의 호스트 함수로 쓸 수 있게 한다 (`daun::functions!` 에 이름을 적는다).
///
/// 함수는 그대로 두고, 인자를 바꿔 부르는 코드와 `fn(…) -> …` 스키마를 만든다. 뒤쪽의 `Option` 인자는 생략할 수 있다.
#[proc_macro_attribute]
pub fn function(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = proc_macro2::TokenStream::from(args);
    let item = syn::parse_macro_input!(item as syn::ItemFn);
    function::expand(args, item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
