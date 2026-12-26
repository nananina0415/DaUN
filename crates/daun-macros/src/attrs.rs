//! `///`, `#[serde(…)]`, `#[daun(…)]` 읽기.

use syn::meta::ParseNestedMeta;
use syn::{Attribute, Expr, ExprLit, Lit, LitStr, Meta, Token};

/// `///` 주석. 줄마다 앞의 빈칸 하나를 뺀다.
pub fn docs(attrs: &[Attribute]) -> String {
    let mut lines = Vec::new();
    for a in attrs {
        let Meta::NameValue(m) = &a.meta else {
            continue;
        };
        let Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) = &m.value
        else {
            continue;
        };
        if m.path.is_ident("doc") {
            for l in s.value().split('\n') {
                lines.push(l.strip_prefix(' ').unwrap_or(l).trim_end().to_string());
            }
        }
    }
    lines.join("\n").trim_matches('\n').to_string()
}

/// serde 와 daun 속성 가운데 모양에 영향을 주는 것
#[derive(Default)]
pub struct Attrs {
    pub rename: Option<String>,
    pub rename_all: Option<Case>,
    pub rename_all_fields: Option<Case>,
    pub default: bool,
    pub deny_unknown: bool,
    pub skip: bool,
    pub untagged: bool,
    pub transparent: bool,
    pub tag: Option<String>,
    /// `#[daun(schema = "…")]`
    pub schema: Option<String>,
    /// 모양을 알 수 없게 하는 serde 속성. `schema` 를 함께 적어야 한다.
    pub opaque: Option<(proc_macro2::Span, String)>,
}

impl Attrs {
    pub fn read(attrs: &[Attribute]) -> syn::Result<Attrs> {
        let mut out = Attrs::default();
        for a in attrs {
            if a.path().is_ident("serde") {
                a.parse_nested_meta(|m| out.serde(m))?;
            } else if a.path().is_ident("daun") {
                a.parse_nested_meta(|m| {
                    if m.path.is_ident("schema") {
                        out.schema = Some(m.value()?.parse::<LitStr>()?.value());
                        Ok(())
                    } else {
                        Err(m.error("쓸 수 있는 것: schema = \"…\""))
                    }
                })?;
            }
        }
        Ok(out)
    }

    fn serde(&mut self, m: ParseNestedMeta) -> syn::Result<()> {
        let name = m
            .path
            .get_ident()
            .map(ToString::to_string)
            .unwrap_or_default();
        match name.as_str() {
            "rename" => self.rename = de_name(&m)?.or(self.rename.take()),
            "rename_all" => {
                if let Some(s) = de_name(&m)? {
                    self.rename_all = Some(Case::parse(&m, &s)?);
                }
            }
            "rename_all_fields" => {
                if let Some(s) = de_name(&m)? {
                    self.rename_all_fields = Some(Case::parse(&m, &s)?);
                }
            }
            "tag" => self.tag = Some(m.value()?.parse::<LitStr>()?.value()),
            "default" => {
                self.default = true;
                skip_value(&m)?;
            }
            "deny_unknown_fields" => self.deny_unknown = true,
            "skip" | "skip_deserializing" => self.skip = true,
            "untagged" => self.untagged = true,
            "transparent" => self.transparent = true,
            "deserialize_with" | "with" | "from" | "try_from" | "remote" | "flatten" | "alias"
            | "content" | "other" => {
                self.opaque = Some((m.path.get_ident().unwrap().span(), name));
                skip_value(&m)?;
            }
            // 직렬화에만 쓰거나 모양과 무관한 속성
            _ => skip_value(&m)?,
        }
        Ok(())
    }

    /// 모양을 직접 적지 않았는데 알 수 없으면 오류
    pub fn known(&self) -> syn::Result<()> {
        match &self.opaque {
            Some((span, name)) if self.schema.is_none() => Err(syn::Error::new(
                *span,
                format!("serde 의 {name} 를 쓰면 모양을 알 수 없습니다. #[daun(schema = \"…\")] 로 적습니다"),
            )),
            _ => Ok(()),
        }
    }
}

/// `= "이름"` 또는 `(deserialize = "이름", …)`
fn de_name(m: &ParseNestedMeta) -> syn::Result<Option<String>> {
    if m.input.peek(Token![=]) {
        return Ok(Some(m.value()?.parse::<LitStr>()?.value()));
    }
    let mut out = None;
    m.parse_nested_meta(|n| {
        let s = n.value()?.parse::<LitStr>()?.value();
        if n.path.is_ident("deserialize") {
            out = Some(s);
        }
        Ok(())
    })?;
    Ok(out)
}

fn skip_value(m: &ParseNestedMeta) -> syn::Result<()> {
    if m.input.peek(Token![=]) {
        m.value()?.parse::<Expr>()?;
    } else if m.input.peek(syn::token::Paren) {
        m.input.parse::<proc_macro2::Group>()?;
    }
    Ok(())
}

/// serde 의 `rename_all`
#[derive(Clone, Copy)]
pub enum Case {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl Case {
    fn parse(m: &ParseNestedMeta, s: &str) -> syn::Result<Case> {
        Ok(match s {
            "lowercase" => Case::Lower,
            "UPPERCASE" => Case::Upper,
            "PascalCase" => Case::Pascal,
            "camelCase" => Case::Camel,
            "snake_case" => Case::Snake,
            "SCREAMING_SNAKE_CASE" => Case::ScreamingSnake,
            "kebab-case" => Case::Kebab,
            "SCREAMING-KEBAB-CASE" => Case::ScreamingKebab,
            _ => return Err(m.error("모르는 rename_all 값입니다")),
        })
    }

    /// `PascalCase` 로 쓴 variant 이름
    pub fn variant(self, name: &str) -> String {
        let mut snake = String::new();
        for (i, c) in name.char_indices() {
            if c.is_uppercase() && i > 0 {
                snake.push('_');
            }
            snake.extend(c.to_lowercase());
        }
        match self {
            Case::Pascal => name.to_string(),
            Case::Lower => name.to_ascii_lowercase(),
            Case::Upper => name.to_ascii_uppercase(),
            Case::Camel => first(name, char::to_ascii_lowercase),
            _ => self.field(&snake),
        }
    }

    /// `snake_case` 로 쓴 필드 이름
    pub fn field(self, name: &str) -> String {
        let pascal = || -> String {
            name.split('_')
                .map(|w| first(w, char::to_ascii_uppercase))
                .collect()
        };
        match self {
            Case::Lower | Case::Snake => name.to_string(),
            Case::Upper | Case::ScreamingSnake => name.to_ascii_uppercase(),
            Case::Pascal => pascal(),
            Case::Camel => first(&pascal(), char::to_ascii_lowercase),
            Case::Kebab => name.replace('_', "-"),
            Case::ScreamingKebab => name.to_ascii_uppercase().replace('_', "-"),
        }
    }
}

fn first(s: &str, f: fn(&char) -> char) -> String {
    let mut c = s.chars();
    c.next()
        .map(|x| f(&x).to_string() + c.as_str())
        .unwrap_or_default()
}
