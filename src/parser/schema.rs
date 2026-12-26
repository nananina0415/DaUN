//! `$$` 블록(스키마 단언) 파싱.
//!
//! 스키마 자리에서는 맨 이름이 타입이다. 조건·리스트·계산된 키 자리에는 평범한 식이 온다.

use std::collections::HashSet;

use super::*;

pub(super) const TOP_ONLY: &str = "$$ 블록은 문서 최상위에만 둘 수 있습니다 (블록 맵)";

/// 항목을 읽는 자리
#[derive(Clone, Copy)]
struct Place {
    /// `$$` 블록 바로 아래인지. 경로 키와 `$이름` 은 여기서만 쓸 수 있다.
    top: bool,
    /// 블록 맵의 들여쓰기. `{ }` 안이면 `None`.
    indent: Option<usize>,
}

impl Parser<'_> {
    /// `$$:` / `$$이름:` 블록 하나. 다음 내용 줄의 처음에서 끝난다.
    pub(super) fn schema_block(&mut self, indent: usize) -> R<()> {
        let start = self.pos;
        if self.patch {
            return Err(self.err(start, "패치 파일에는 $$ 블록을 쓸 수 없습니다"));
        }
        if indent != 0 {
            return Err(self.err(start, TOP_ONLY));
        }
        self.pos += 2;
        let name = Some(self.ident().to_string()).filter(|n| !n.is_empty());
        let span = self.span_from(start);
        match &name {
            Some(n) if !self.schema_names.insert(n.clone()) => {
                return Err(self.err(start, format!("$${n} 블록이 이 파일에 이미 있습니다")));
            }
            None if self.schemas.iter().any(|b| b.name.is_none()) => {
                return Err(self.err(start, "이름 없는 $$ 블록은 문서에 하나만 둘 수 있습니다"));
            }
            _ => {}
        }
        self.skip_spaces();
        self.expect(b':', "$$ 블록은 $$: 또는 $$이름: 으로 씁니다")?;
        let is_let = name.as_deref() == Some(LET_BLOCK);
        self.in_let = is_let;
        let entries = self.schema_block_body(indent, start);
        self.in_let = false;
        let entries = entries?;
        if is_let {
            for e in &entries {
                if let Some(at) = not_type_name(e) {
                    self.soft(self.err(
                        at,
                        "$$let 에는 '대문자로 시작하는 이름: 스키마' 나 ...(import \"경로\" \"$$let\") 만 씁니다",
                    ))?;
                }
            }
        }
        self.schemas.push(SchemaBlock {
            name,
            entries,
            span,
        });
        Ok(())
    }

    fn schema_block_body(&mut self, indent: usize, start: usize) -> R<Vec<SchemaEntry>> {
        let entries = if self.rest_blank() {
            let ind = self.schema_indent(indent, start)?;
            self.schema_block_map(ind, true)?
        } else if self.peek() == Some(b'{') {
            let e = self.schema_flow_map(true)?;
            self.end_line()?;
            self.skip_blank_lines();
            e
        } else {
            return Err(self.err(self.pos, "$$ 블록에는 '대상: 스키마' 를 씁니다"));
        };
        Ok(entries)
    }

    /// `키:` 뒤가 빈 줄일 때 다음 줄부터의 블록으로 넘어가 들여쓰기를 돌려준다
    fn schema_indent(&mut self, indent: usize, key_at: usize) -> R<usize> {
        self.end_line()?;
        self.skip_blank_lines();
        let ind = if self.eof() || self.is_doc_sep() {
            0
        } else {
            self.measure_indent()?
        };
        if ind <= indent {
            // 복구할 때 이 줄부터 다시 읽도록 줄 처음으로 돌아간다
            self.pos -= ind;
            return Err(self.err(key_at, "스키마가 없습니다"));
        }
        Ok(ind)
    }

    fn schema_block_map(&mut self, indent: usize, top: bool) -> R<Vec<SchemaEntry>> {
        let place = Place {
            top,
            indent: Some(indent),
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        loop {
            let at = self.pos;
            match self.schema_entry(place, &mut seen) {
                Ok(e) => out.push(e),
                Err(e) => {
                    self.soft(e)?;
                    self.skip_entry(indent, at);
                }
            }
            if !self.next_line_in_block(indent)? {
                return Ok(out);
            }
        }
    }

    fn schema_flow_map(&mut self, top: bool) -> R<Vec<SchemaEntry>> {
        let start = self.pos;
        self.pos += 1; // '{'
        let place = Place { top, indent: None };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        self.flow_items(start, b'}', |p| {
            out.push(p.schema_entry(place, &mut seen)?);
            Ok(())
        })?;
        Ok(out)
    }

    fn schema_entry(&mut self, place: Place, seen: &mut HashSet<String>) -> R<SchemaEntry> {
        let start = self.pos;
        if self.starts("...") {
            self.pos += 3;
            let entry = match self.peek() {
                Some(b'(' | b'{') => SchemaEntry::Spread(self.schema_spread(place.top, false)?),
                Some(b'@' | b'$') => {
                    return Err(self.err(
                        self.pos,
                        "스키마에서는 (import …), (when …), (if …), (merge …), { … } 만 펼칠 수 있습니다",
                    ))
                }
                _ if place.top => {
                    return Err(self.err(
                        start,
                        "식 없는 ... 은 맵 스키마 안에서만 씁니다 ($$ 블록에 적지 않은 키는 원래 검사하지 않습니다)",
                    ))
                }
                _ => SchemaEntry::Open(self.span_from(start)),
            };
            if place.indent.is_some() {
                self.end_line()?;
                self.skip_blank_lines();
            }
            return Ok(entry);
        }
        let key = self.schema_key(place.top)?;
        let span = self.span_from(start);
        if !matches!(key, SchemaKey::Computed(_)) {
            let text = self.src[start..self.pos].to_string();
            if !seen.insert(text.clone()) {
                return Err(self.err(start, format!("'{text}' 가 같은 스키마에 두 번 있습니다")));
            }
        }
        let optional = self.peek() == Some(b'?');
        if optional {
            if place.top {
                return Err(self.err(
                    self.pos,
                    "$$ 블록의 대상에는 ? 를 붙이지 않습니다 (대상이 없으면 원래 검사하지 않습니다)",
                ));
            }
            self.pos += 1;
        }
        let schema = match place.indent {
            Some(indent) => {
                self.skip_spaces();
                self.expect(b':', "':' 가 와야 합니다")?;
                if self.rest_blank() {
                    let ind = self.schema_indent(indent, start)?;
                    let at = self.pos;
                    let entries = self.schema_block_map(ind, false)?;
                    SchemaNode {
                        kind: SchemaKind::Map(entries),
                        span: self.span_from(at),
                    }
                } else {
                    let s = self.schema(false, false)?;
                    self.end_line()?;
                    self.skip_blank_lines();
                    s
                }
            }
            None => {
                self.skip_ws_flow();
                self.expect(b':', "':' 가 와야 합니다")?;
                self.skip_ws_flow();
                self.schema(true, false)?
            }
        };
        Ok(SchemaEntry::Field {
            key,
            optional,
            schema,
            span,
        })
    }

    fn schema_key(&mut self, top: bool) -> R<SchemaKey> {
        let start = self.pos;
        match self.peek() {
            Some(b'(') => Ok(SchemaKey::Computed(self.paren()?)),
            Some(b'$') if top => {
                self.pos += 1;
                if !self.peek().is_some_and(is_ident_start) {
                    return Err(self.err(self.pos, "$ 다음에 이름이 와야 합니다"));
                }
                Ok(SchemaKey::Param {
                    name: self.ident().to_string(),
                    path: self.path_tail()?,
                })
            }
            Some(b'$') => Err(self.err(
                start,
                "플레이스홀더 단언은 $$ 블록 바로 아래에만 쓸 수 있습니다",
            )),
            Some(c) if is_ident_start(c) || c == b'"' => {
                let mut path = vec![self.seg()?];
                path.extend(self.path_tail()?);
                if !top && path.len() > 1 {
                    return Err(self.err(
                        start,
                        "경로 키는 $$ 블록 바로 아래에만 쓸 수 있습니다 (점이 들어간 키는 따옴표로 씁니다)",
                    ));
                }
                Ok(SchemaKey::Path(path))
            }
            _ => Err(self.err(start, "키가 와야 합니다")),
        }
    }

    /// `...` 뒤의 식. `in_merge` 이면 `for` 도 쓸 수 있다.
    fn schema_spread(&mut self, top: bool, in_merge: bool) -> R<SchemaSpread> {
        let start = self.pos;
        match self.peek() {
            Some(b'{') => return Ok(SchemaSpread::Entries(self.schema_flow_map(top)?)),
            Some(b'(') => {}
            _ => return Err(self.err(start, "펼칠 스키마 { … } 가 와야 합니다")),
        }
        self.pos += 1;
        self.skip_ws_flow();
        let head = self.ident();
        self.skip_ws_flow();
        let spread = match head {
            "import" if !top => {
                return Err(self.err(
                    start,
                    "$$ 블록 임포트는 $$ 블록 바로 아래에서만 펼칠 수 있습니다",
                ))
            }
            "import" => {
                self.pos = start;
                let node = self.sexpr()?;
                let named = matches!(&node.kind, NodeKind::Call { args, .. }
                    if matches!(&args[..], [p, n] if matches!(&p.kind, NodeKind::Str(_))
                        && matches!(&n.kind, NodeKind::Str(n) if n.len() > 2 && n.starts_with("$$"))));
                if !named {
                    return Err(self.err(start, "사용법: ...(import \"경로\" \"$$이름\")"));
                }
                let NodeKind::Call { args, .. } = &node.kind else {
                    unreachable!("위에서 확인했다")
                };
                let types = matches!(&args[1].kind, NodeKind::Str(n) if n[2..] == *LET_BLOCK);
                if types != self.in_let {
                    let message = if types {
                        "$$let 은 $$let 블록 안에서만 펼칩니다"
                    } else {
                        "$$let 블록에는 다른 $$let 만 펼칠 수 있습니다"
                    };
                    return Err(self.err(start, message));
                }
                return Ok(SchemaSpread::Import(node));
            }
            "when" => {
                let c = self.value()?;
                self.skip_ws_flow();
                SchemaSpread::When(c, Box::new(self.schema_spread(top, in_merge)?))
            }
            "if" => {
                let c = self.value()?;
                self.skip_ws_flow();
                let a = self.schema_spread(top, in_merge)?;
                self.skip_ws_flow();
                let b = self.schema_spread(top, in_merge)?;
                SchemaSpread::If(c, Box::new(a), Box::new(b))
            }
            "merge" => {
                let mut all = Vec::new();
                while !matches!(self.peek(), None | Some(b')')) {
                    all.push(self.schema_spread(top, true)?);
                    self.skip_ws_flow();
                }
                SchemaSpread::Merge(all)
            }
            "for" if in_merge => {
                let usage =
                    "사용법: (for 이름 in 리스트 { … }) 또는 (for 이름 in 리스트 where 조건 { … })";
                let at = self.pos;
                let var = self.ident().to_string();
                let var_span = self.span_from(at);
                self.skip_ws_flow();
                if var.is_empty() || var == "self" || self.ident() != "in" {
                    return Err(self.err(start, usage));
                }
                self.skip_ws_flow();
                let list = self.value()?;
                self.skip_ws_flow();
                let cond = if self.peek_word() == "where" {
                    self.ident();
                    self.skip_ws_flow();
                    let c = self.value()?;
                    self.skip_ws_flow();
                    Some(c)
                } else {
                    None
                };
                SchemaSpread::For {
                    var,
                    var_span,
                    list,
                    cond,
                    body: Box::new(self.schema_spread(top, false)?),
                }
            }
            "for" => {
                return Err(self.err(
                    start,
                    "반복은 ...(merge (for 이름 in 리스트 { … })) 로 씁니다",
                ))
            }
            _ => {
                return Err(self.err(
                    start,
                    "스키마에서는 import, when, if, merge 식만 펼칠 수 있습니다",
                ))
            }
        };
        self.skip_ws_flow();
        self.expect(b')', "')' 가 와야 합니다")?;
        Ok(spread)
    }

    // ── 타입 ──────────────────────────────────────────────────

    fn schema_skip(&mut self, flow: bool) {
        if flow {
            self.skip_ws_flow();
        } else {
            self.skip_spaces();
        }
    }

    /// 다음 글자가 `|` 이면 읽는다. 쉼표는 건너뛰지 않는다.
    fn schema_bar(&mut self, flow: bool) -> bool {
        let save = self.pos;
        loop {
            match self.peek() {
                Some(b' ' | b'\t') => self.pos += 1,
                Some(b'\n' | b'\r') if flow => self.pos += 1,
                Some(b'#') if flow => self.skip_comment(),
                Some(b'|') => {
                    self.pos += 1;
                    return true;
                }
                _ => {
                    self.pos = save;
                    return false;
                }
            }
        }
    }

    /// 스키마 하나 (`A | B` 포함). `flow`: 괄호 안이라 줄바꿈을 무시한다. `result`: 함수의 결과 자리라 `!` 를 쓸 수 있다.
    fn schema(&mut self, flow: bool, result: bool) -> R<SchemaNode> {
        let start = self.pos;
        let first = self.schema_one(flow, result)?;
        if !self.schema_bar(flow) {
            return Ok(first);
        }
        let mut all = vec![first];
        loop {
            self.schema_skip(flow);
            all.push(self.schema_one(flow, result)?);
            let end = self.pos;
            if !self.schema_bar(flow) {
                self.pos = end;
                return Ok(SchemaNode {
                    kind: SchemaKind::Union(all),
                    span: self.span_from(start),
                });
            }
        }
    }

    fn schema_one(&mut self, flow: bool, result: bool) -> R<SchemaNode> {
        let start = self.pos;
        let kind = match self.peek() {
            Some(b'!') if result => {
                self.pos += 1;
                return Ok(SchemaNode {
                    kind: SchemaKind::Nothing,
                    span: self.span_from(start),
                });
            }
            Some(b'!') => {
                return Err(self.err(
                    start,
                    "! 는 함수의 결과 타입에서만 쓸 수 있습니다 (없어도 되는 키는 키?: 타입)",
                ))
            }
            Some(b'{') => SchemaKind::Map(self.schema_flow_map(false)?),
            Some(b'[') => SchemaKind::List(Box::new(self.schema_list()?)),
            Some(b'(') => self.schema_paren()?,
            Some(b'"') => SchemaKind::Literal(Literal::Str(self.string()?)),
            Some(c)
                if c.is_ascii_digit()
                    || c == b'-' && self.peek_n(1).is_some_and(|c| c.is_ascii_digit()) =>
            {
                SchemaKind::Literal(match self.number()? {
                    NodeKind::Int(i) => Literal::Int(i),
                    NodeKind::Float(x) => Literal::Float(x),
                    _ => unreachable!("숫자는 정수나 실수다"),
                })
            }
            Some(c) if is_ident_start(c) => {
                let w = self.ident();
                if w == "true" || w == "false" {
                    SchemaKind::Literal(Literal::Bool(w == "true"))
                } else if w == "fn" {
                    self.schema_fn(start, flow)?
                } else if let Some(t) = BasicType::ALL.into_iter().find(|t| t.name() == w) {
                    SchemaKind::Type(t)
                } else if w.starts_with(|c: char| c.is_ascii_uppercase()) {
                    SchemaKind::Named(w.to_string())
                } else {
                    let known = BasicType::ALL.map(BasicType::name).join(", ");
                    self.soft(self.err(
                        start,
                        format!("알 수 없는 타입 '{w}' 입니다 (타입: {known}, $$let 에서 정한 대문자 이름, fn(…) -> …). 문자열 값이면 따옴표로 감싸세요: \"{w}\""),
                    ))?;
                    SchemaKind::Invalid
                }
            }
            Some(b'@' | b'$') => {
                return Err(self.err(start, "스키마 자리에는 참조를 쓸 수 없습니다"))
            }
            _ => {
                self.soft(self.err(start, "타입이 와야 합니다"))?;
                SchemaKind::Invalid
            }
        };
        let mut node = SchemaNode {
            kind,
            span: self.span_from(start),
        };
        if self.peek() == Some(b'?') {
            self.pos += 1;
            node = SchemaNode {
                kind: SchemaKind::Nullable(Box::new(node)),
                span: self.span_from(start),
            };
        }
        Ok(node)
    }

    /// `match` 의 패턴 하나 (`A | B` 포함)
    pub(super) fn pattern(&mut self) -> R<SchemaNode> {
        let start = self.pos;
        let s = self.schema(true, false)?;
        let all = match &s.kind {
            SchemaKind::Union(all) => &all[..],
            _ => std::slice::from_ref(&s),
        };
        if all.iter().any(|s| matches!(s.kind, SchemaKind::Fn(_))) {
            self.soft(self.err(start, "함수 타입은 match 의 패턴으로 쓸 수 없습니다"))?;
        }
        let mut exprs = Vec::new();
        schema_exprs(&s, &mut exprs);
        if let Some(n) = exprs.first() {
            self.soft(self.err(n.span.start, "match 의 패턴에는 식을 쓸 수 없습니다"))?;
        }
        Ok(s)
    }

    /// `[스키마]`
    fn schema_list(&mut self) -> R<SchemaNode> {
        self.pos += 1;
        self.skip_ws_flow();
        let item = self.schema(true, false)?;
        self.skip_ws_flow();
        self.expect(b']', "리스트 스키마에는 항목 타입 하나만 씁니다: [int]")?;
        Ok(item)
    }

    /// 묶음 `(A | B)`, 또는 조건 `(if 조건 A B)`, `(when 조건 A)`
    fn schema_paren(&mut self) -> R<SchemaKind> {
        let start = self.pos;
        self.pos += 1;
        self.skip_ws_flow();
        let word = self.peek_word();
        let kind = match word {
            "if" | "when" => {
                self.ident();
                self.skip_ws_flow();
                let c = self.value()?;
                self.skip_ws_flow();
                let a = Box::new(self.schema(true, false)?);
                if word == "when" {
                    SchemaKind::When(c, a)
                } else {
                    self.skip_ws_flow();
                    SchemaKind::If(c, a, Box::new(self.schema(true, false)?))
                }
            }
            "for" | "let" | "merge" | "import" | "default" | "calc" => {
                return Err(self.err(
                    start,
                    format!("스키마 자리에는 ({word} …) 를 쓸 수 없습니다"),
                ))
            }
            _ => self.schema(true, false)?.kind,
        };
        self.skip_ws_flow();
        self.expect(b')', "')' 가 와야 합니다")?;
        Ok(kind)
    }

    /// `fn` 다음: `(필수; 선택, ...[나머지]) -> 결과`
    fn schema_fn(&mut self, start: usize, flow: bool) -> R<SchemaKind> {
        self.expect(
            b'(',
            "함수 타입은 fn(인자 타입, …) -> 결과 타입 으로 씁니다",
        )?;
        let mut required = Vec::new();
        let mut optional = None;
        let mut rest = None;
        loop {
            self.skip_ws_flow();
            let at = self.pos;
            match self.peek() {
                None => return Err(self.err(start, "닫는 ) 가 없습니다")),
                Some(b')') => {
                    self.pos += 1;
                    break;
                }
                _ if rest.is_some() => {
                    return Err(
                        self.err(at, "...[타입] 은 인자 목록의 맨 뒤에 하나만 쓸 수 있습니다")
                    )
                }
                Some(b';') if optional.is_some() => {
                    return Err(self.err(at, "인자 목록에 ; 는 한 번만 쓸 수 있습니다"))
                }
                Some(b';') => {
                    self.pos += 1;
                    optional = Some(Vec::new());
                }
                _ if self.starts("...") => {
                    self.pos += 3;
                    if self.peek() != Some(b'[') {
                        return Err(self.err(at, "나머지 인자는 ...[타입] 으로 씁니다"));
                    }
                    rest = Some(self.schema_list()?);
                }
                _ => {
                    let t = self.schema(true, false)?;
                    if self.pos == at {
                        return Err(self.err(at, "인자 타입이나 ) 가 와야 합니다"));
                    }
                    optional.as_mut().unwrap_or(&mut required).push(t);
                }
            }
        }
        self.schema_skip(flow);
        if !self.starts("->") {
            return Err(self.err(start, "함수의 결과 타입이 없습니다: fn(…) -> 결과 타입"));
        }
        self.pos += 2;
        self.schema_skip(flow);
        let result = self.schema(flow, true)?;
        Ok(SchemaKind::Fn(Box::new(SchemaFn {
            required,
            optional: optional.unwrap_or_default(),
            rest,
            result,
        })))
    }
}

/// `$$let` 의 항목이 타입 이름 정의가 아니면 그 자리
fn not_type_name(e: &SchemaEntry) -> Option<usize> {
    match e {
        SchemaEntry::Field {
            key: SchemaKey::Path(p),
            optional: false,
            ..
        } if matches!(&p[..], [Seg::Key(k)] if is_type_name(k)) => None,
        SchemaEntry::Field { span, .. } => Some(span.start),
        // 펼칠 수 있는 것이 $$let 임포트뿐인지는 읽을 때 확인했다
        SchemaEntry::Spread(SchemaSpread::Import(_)) => None,
        SchemaEntry::Spread(s) => Some(spread_start(s)),
        SchemaEntry::Open(s) => Some(s.start),
    }
}

fn spread_start(s: &SchemaSpread) -> usize {
    let block = SchemaBlock {
        name: None,
        entries: vec![SchemaEntry::Spread(s.clone())],
        span: Span::default(),
    };
    let exprs = block.exprs();
    exprs.iter().map(|n| n.span.start).min().unwrap_or(0)
}

/// `$$let` 에서 정할 수 있는 이름: 대문자로 시작하는 식별자
pub(crate) fn is_type_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase()) && s.bytes().all(is_ident_char)
}
