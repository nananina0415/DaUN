//! 문자열 → 구문 트리.
//!
//! - 블록 구조(들여쓰기)는 줄 단위로, `{ } [ ] ( )` 안은 들여쓰기·줄바꿈 무시.
//! - 구조 문자는 전부 ASCII 라서 바이트 단위로 읽는다 (문자열·주석 안의 UTF-8 은 그대로 통과).

use std::collections::HashSet;

use crate::ast::*;
use crate::error::Error;

mod schema;

type R<T> = Result<T, Error>;

/// 중위식 연산자 우선순위 (왼쪽, 오른쪽)
fn binding_power(op: &str) -> (u8, u8) {
    match op {
        "or" => (1, 2),
        "and" => (3, 4),
        "==" | "!=" => (5, 6),
        "<" | "<=" | ">" | ">=" => (7, 8),
        "+" | "-" => (9, 10),
        "*" | "/" => (11, 12),
        _ => unreachable!("unknown operator {op}"),
    }
}
const UNARY_BP: u8 = 13;
const NOT_BP: u8 = 5;

/// 머리에 오면 안쪽을 중위식으로 읽는 형식
const INFIX_HEADS: [&str; 5] = ["calc", "int", "float", "bool", "str"];

/// 첫 인자로 함수를 받는 내장 함수
const LIST_HEADS: [&str; 4] = ["map", "filter", "fold", "flatmap"];

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}
fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

pub(crate) struct Parser<'s> {
    src: &'s str,
    b: &'s [u8],
    pos: usize,
    /// 이미 나온 문서 레이블
    labels: HashSet<String>,
    /// 위치에 붙일 파일 번호
    file: usize,
    /// 패치 파일: 키 앞 표시(`+ = !`)와 `self` 를 쓸 수 있다
    patch: bool,
    /// 지금 문서에서 읽은 `$$` 블록들
    schemas: Vec<SchemaBlock>,
    /// 이미 나온 `$$` 블록 이름
    schema_names: HashSet<String>,
    /// 오류가 있어도 계속 읽는 방식이면 지금까지의 오류들. 아니면 `None`.
    errors: Option<Vec<Error>>,
    /// 지금 들어와 있는 괄호 수 (오류 복구용)
    depth: usize,
    /// `$$let` 블록을 읽는 중
    in_let: bool,
}

impl<'s> Parser<'s> {
    pub(crate) fn new(src: &'s str) -> Self {
        Parser::with_file(src, 0)
    }

    pub(crate) fn with_file(src: &'s str, file: usize) -> Self {
        Parser {
            src,
            b: src.as_bytes(),
            pos: 0,
            labels: HashSet::new(),
            file,
            patch: false,
            schemas: Vec::new(),
            schema_names: HashSet::new(),
            errors: None,
            depth: 0,
            in_let: false,
        }
    }

    /// 패치 파일 파서
    pub(crate) fn patch(src: &'s str, file: usize) -> Self {
        Parser {
            patch: true,
            ..Parser::with_file(src, file)
        }
    }

    /// 패치 파일에서 키 앞 표시가 있으면 그 종류 (읽지 않음)
    fn peek_mark(&self) -> Option<Mark> {
        if !self.patch {
            return None;
        }
        let mark = match self.peek()? {
            b'+' => Mark::Add,
            b'=' => Mark::Replace,
            b'!' => Mark::Delete,
            _ => return None,
        };
        self.peek_n(1)
            .is_some_and(|c| is_ident_start(c) || c == b'"')
            .then_some(mark)
    }

    // ── 오류 복구 ──────────────────────────────────────────────

    /// 오류를 모으면서 끝까지 읽는다. 읽지 못한 값은 `NodeKind::Invalid` 가 된다.
    pub(crate) fn parse_lenient(mut self) -> (Vec<Document>, Vec<Error>) {
        self.errors = Some(Vec::new());
        let docs = match self.parse_file() {
            Ok(d) => d,
            Err(e) => {
                self.errors.get_or_insert_default().push(e);
                Vec::new()
            }
        };
        (docs, self.errors.unwrap_or_default())
    }

    fn lenient(&self) -> bool {
        self.errors.is_some()
    }

    /// 복구할 수 있는 오류: 모으는 중이면 적어 두고 계속한다
    fn soft(&mut self, e: Error) -> R<()> {
        match &mut self.errors {
            Some(all) => {
                // 한 자리의 오류는 하나만 남긴다
                if !all.iter().any(|x| (x.line, x.column) == (e.line, e.column)) {
                    all.push(e);
                }
                Ok(())
            }
            None => Err(e),
        }
    }

    /// 복구할 수 있는 오류를 적고, 읽지 못한 값을 돌려준다
    fn soft_node(&mut self, start: usize, e: Error) -> R<Node> {
        self.soft(e)?;
        Ok(Node {
            kind: NodeKind::Invalid,
            span: self.span_from(start),
        })
    }

    /// 오류를 적지 않고 미리 읽어 본다
    fn probe<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let errors = self.errors.take();
        let depth = self.depth;
        let r = f(self);
        self.errors = errors;
        self.depth = depth;
        r
    }

    /// 괄호 안을 끝내야 하는지: 파일 끝, 또는 (복구 중에) 닫히지 않은 채 다음 최상위 항목이 시작됨
    fn flow_eof(&self) -> bool {
        if self.eof() {
            return true;
        }
        if !self.lenient() || self.col() != 0 {
            return false;
        }
        let word = self.peek_word();
        self.is_doc_sep()
            || self.starts("$$")
            || !word.is_empty() && self.b.get(self.pos + word.len()) == Some(&b':')
    }

    /// `start` 에서 시작한 읽지 못한 값을 건너뛴다. 괄호로 시작하면 짝이 맞는 괄호까지.
    fn skip_bad(&mut self, start: usize) {
        self.pos = start;
        let mut open = 0usize;
        while !self.flow_eof() || self.pos == start && !self.eof() {
            match self.b[self.pos] {
                b'"' => {
                    let at = self.pos;
                    if self.string().is_err() {
                        self.pos = at + 1;
                        while !matches!(self.peek(), None | Some(b'\n')) {
                            self.pos += 1;
                        }
                    }
                    continue;
                }
                b'#' => {
                    self.skip_comment();
                    continue;
                }
                b'(' | b'[' | b'{' => open += 1,
                b')' | b']' | b'}' => {
                    if open == 0 {
                        return;
                    }
                    open -= 1;
                    if open == 0 {
                        self.pos += 1;
                        return;
                    }
                }
                b' ' | b'\t' | b',' if open == 0 && self.depth > 0 => return,
                b'\n' | b'\r' if open == 0 => return,
                _ => {}
            }
            self.pos += 1;
        }
    }

    /// 줄 끝까지 건너뛴다
    fn skip_line(&mut self) {
        while !matches!(self.peek(), None | Some(b'\n')) {
            self.pos += 1;
        }
        if !self.eof() {
            self.pos += 1;
        }
    }

    /// `at` 에서 시작한 읽지 못한 블록 항목을 건너뛴다: 지금 줄과 그보다 깊은 줄들
    fn skip_entry(&mut self, indent: usize, at: usize) {
        self.depth = 0;
        if self.col() != 0 || self.pos == at {
            self.skip_line();
        }
        loop {
            self.skip_blank_lines();
            let ls = self.pos;
            self.skip_spaces();
            let ind = self.pos - ls;
            self.pos = ls;
            if self.eof() || ind <= indent {
                return;
            }
            self.skip_line();
        }
    }

    // ── 기본 도구 ──────────────────────────────────────────────

    fn err(&self, pos: usize, msg: impl Into<String>) -> Error {
        Error::at(self.src, pos, msg)
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }
    fn peek_n(&self, n: usize) -> Option<u8> {
        self.b.get(self.pos + n).copied()
    }
    fn eof(&self) -> bool {
        self.pos >= self.b.len()
    }
    fn starts(&self, s: &str) -> bool {
        self.b[self.pos..].starts_with(s.as_bytes())
    }
    fn span_from(&self, start: usize) -> Span {
        Span {
            start,
            end: self.pos,
            file: self.file,
        }
    }
    fn expect(&mut self, c: u8, what: &str) -> R<()> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(self.pos, what))
        }
    }
    /// 현재 줄에서의 열 (바이트). 들여쓰기 계산용이라 앞부분은 공백과 '-' 뿐이다.
    fn col(&self) -> usize {
        let ls = self.b[..self.pos]
            .iter()
            .rposition(|&c| c == b'\n')
            .map_or(0, |i| i + 1);
        self.pos - ls
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }
    fn skip_comment(&mut self) {
        if self.peek() == Some(b'#') {
            while !matches!(self.peek(), None | Some(b'\n')) {
                self.pos += 1;
            }
        }
    }
    /// 공백·주석을 건너뛰고 줄 끝(또는 파일 끝)이면 true
    fn rest_blank(&mut self) -> bool {
        self.skip_spaces();
        self.skip_comment();
        matches!(self.peek(), None | Some(b'\n' | b'\r'))
    }
    fn end_line(&mut self) -> R<()> {
        if !self.rest_blank() {
            if self.lenient() && self.col() == 0 {
                return Ok(());
            }
            self.soft(self.err(self.pos, "줄 끝에 예상치 못한 내용이 있습니다"))?;
            while !matches!(self.peek(), None | Some(b'\n' | b'\r')) {
                self.pos += 1;
            }
        }
        if self.peek() == Some(b'\r') {
            self.pos += 1;
        }
        if self.peek() == Some(b'\n') {
            self.pos += 1;
        }
        Ok(())
    }
    /// 줄 처음에서 호출. 빈 줄과 주석 줄을 건너뛴다.
    fn skip_blank_lines(&mut self) {
        loop {
            let ls = self.pos;
            self.skip_spaces();
            self.skip_comment();
            match self.peek() {
                None => return,
                Some(b'\n') => self.pos += 1,
                Some(b'\r') if self.peek_n(1) == Some(b'\n') => self.pos += 2,
                _ => {
                    self.pos = ls;
                    return;
                }
            }
        }
    }
    /// 줄 처음에서 호출. 들여쓰기 칸 수를 세고 내용 앞으로 이동한다.
    fn measure_indent(&mut self) -> R<usize> {
        let start = self.pos;
        while self.peek() == Some(b' ') {
            self.pos += 1;
        }
        if self.peek() == Some(b'\t') {
            self.soft(self.err(self.pos, "들여쓰기에는 탭을 쓸 수 없습니다 (공백만)"))?;
            self.skip_spaces();
        }
        Ok(self.pos - start)
    }
    fn is_doc_sep(&self) -> bool {
        self.col() == 0
            && self.starts("---")
            && matches!(
                self.peek_n(3),
                None | Some(b' ' | b'\t' | b'\n' | b'\r' | b'#')
            )
    }
    /// `{ } [ ] ( )` 안: 공백, 줄바꿈, 쉼표, 주석을 모두 건너뛴다.
    fn skip_ws_flow(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r' | b',') => self.pos += 1,
                Some(b'#') => self.skip_comment(),
                _ => return,
            }
        }
    }
    fn ident(&mut self) -> &'s str {
        let start = self.pos;
        while self.peek().is_some_and(is_ident_char) {
            self.pos += 1;
        }
        &self.src[start..self.pos]
    }
    fn peek_word(&self) -> &'s str {
        let mut end = self.pos;
        while self.b.get(end).copied().is_some_and(is_ident_char) {
            end += 1;
        }
        &self.src[self.pos..end]
    }

    // ── 파일 / 문서 ────────────────────────────────────────────

    pub(crate) fn parse_file(&mut self) -> R<Vec<Document>> {
        // 머리 줄은 `#` 로 시작하므로 이어서 읽을 때는 주석으로 건너뛴다
        if let Err(e) = crate::header::expect_kind(self.src, self.patch) {
            self.soft(e)?;
        }
        let mut docs: Vec<Document> = Vec::new();
        self.skip_blank_lines();
        let mut label = None;
        if self.is_doc_sep() {
            label = self.doc_sep()?;
        }
        loop {
            let start = self.pos;
            let (body, end, more, next) = self.parse_document()?;
            let (name, label_span) = label.unzip();
            docs.push(Document {
                label: name,
                label_span,
                span: Span {
                    start,
                    end,
                    file: self.file,
                },
                body,
                schemas: std::mem::take(&mut self.schemas),
            });
            if !more {
                return Ok(docs);
            }
            label = next;
        }
    }

    /// `---` 와 뒤따르는 레이블(선택)을 읽는다. 레이블은 파일 안에서 겹칠 수 없다.
    fn doc_sep(&mut self) -> R<Option<(String, Span)>> {
        self.pos += 3;
        self.skip_spaces();
        let label = if self.peek().is_some_and(is_ident_start) {
            let at = self.pos;
            let name = self.ident().to_string();
            if !self.labels.insert(name.clone()) {
                self.soft(self.err(at, format!("레이블 '{name}' 이 이미 있습니다")))?;
            }
            Some((name, self.span_from(at)))
        } else {
            None
        };
        self.end_line()?;
        Ok(label)
    }

    /// (문서 내용, 끝나는 자리, 뒤에 문서가 더 있는지, 다음 문서의 레이블)
    #[allow(clippy::type_complexity)]
    fn parse_document(&mut self) -> R<(Node, usize, bool, Option<(String, Span)>)> {
        self.skip_blank_lines();
        let start = self.pos;
        let empty = |p: &Self| Node {
            kind: NodeKind::Map(Vec::new()),
            span: p.span_from(start),
        };
        if self.eof() {
            return Ok((empty(self), self.pos, false, None));
        }
        if self.is_doc_sep() {
            let n = empty(self);
            let end = self.pos;
            let next = self.doc_sep()?;
            return Ok((n, end, true, next));
        }
        let ind = self.measure_indent()?;
        if ind != 0 {
            self.soft(self.err(self.pos, "문서 최상위는 들여쓰기 없이 시작해야 합니다"))?;
        }
        let mut node = self.parse_block(ind)?;
        loop {
            let end = self.pos;
            if self.eof() {
                return Ok((node, end, false, None));
            }
            if self.is_doc_sep() {
                let next = self.doc_sep()?;
                return Ok((node, end, true, next));
            }
            let ind = self.measure_indent()?;
            self.soft(self.err(self.pos, "들여쓰기가 맞지 않거나 예상치 못한 내용입니다"))?;
            // 복구: 남은 내용을 같은 문서의 항목으로 이어 읽는다
            let more = self.parse_block(ind)?;
            if self.pos == end {
                self.skip_line();
                self.skip_blank_lines();
            }
            match (&mut node.kind, more.kind) {
                (NodeKind::Map(a), NodeKind::Map(b)) => a.extend(b),
                (NodeKind::Map(_) | NodeKind::List(_), _) => {}
                (_, NodeKind::Map(b)) => node.kind = NodeKind::Map(b),
                _ => {}
            }
            node.span.end = self.pos;
        }
    }

    // ── 블록 (들여쓰기) ────────────────────────────────────────
    // 모든 블록 함수는 내용의 첫 글자에서 시작해서, 다음 내용 줄의 처음(들여쓰기 전)에서 끝난다.

    fn parse_block(&mut self, indent: usize) -> R<Node> {
        if self.is_list_item() {
            self.parse_block_list(indent)
        } else if self.is_map_entry_start() {
            self.parse_block_map(indent)
        } else {
            let v = self.value()?;
            self.end_line()?;
            self.skip_blank_lines();
            Ok(v)
        }
    }

    fn is_list_item(&self) -> bool {
        self.peek() == Some(b'-')
            && matches!(self.peek_n(1), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
    }

    /// `키:` / `"키":` / `(식):` / `...` 로 시작하는 줄인지 (읽지 않고 확인)
    fn is_map_entry_start(&mut self) -> bool {
        if self.starts("...") || self.starts("$$") {
            return true;
        }
        let save = self.pos;
        let mark = self.peek_mark();
        if mark.is_some() {
            self.pos += 1;
        }
        let ok = match self.peek() {
            Some(c) if is_ident_start(c) => {
                self.ident();
                true
            }
            Some(b'"') if !self.starts("\"\"\"") => self.string().is_ok(),
            Some(b'(') => self.probe(|p| p.paren().is_ok()),
            _ => false,
        };
        let result = ok && {
            self.skip_spaces();
            // `!키` 는 값이 없다
            if mark == Some(Mark::Delete) {
                let blank = self.rest_blank();
                self.pos = save;
                return blank;
            }
            self.peek() == Some(b':')
                && matches!(
                    self.peek_n(1),
                    None | Some(b' ' | b'\t' | b'\n' | b'\r' | b'#')
                )
        };
        self.pos = save;
        result
    }

    /// 다음 내용 줄로 넘어가서, 같은 블록이 이어지면 true (들여쓰기를 읽은 상태).
    /// 블록이 끝나면 false (줄 처음으로 되돌린 상태).
    fn next_line_in_block(&mut self, indent: usize) -> R<bool> {
        if self.eof() || self.is_doc_sep() {
            return Ok(false);
        }
        let ls = self.pos;
        let ind = self.measure_indent()?;
        if ind < indent {
            self.pos = ls;
            return Ok(false);
        }
        if ind > indent {
            self.soft(self.err(self.pos, "들여쓰기가 맞지 않습니다 (위 항목보다 깊습니다)"))?;
            self.skip_entry(indent, self.pos);
            return self.next_line_in_block(indent);
        }
        Ok(true)
    }

    fn parse_block_map(&mut self, indent: usize) -> R<Node> {
        let start = self.pos;
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        loop {
            let at = self.pos;
            if let Err(e) = self.block_entry(indent, &mut entries, &mut seen) {
                self.soft(e)?;
                self.skip_entry(indent, at);
            }
            if !self.next_line_in_block(indent)? {
                break;
            }
            while self.is_list_item() || !self.is_map_entry_start() {
                let at = self.pos;
                self.soft(self.err(at, "맵 항목(키: 값)이 와야 합니다"))?;
                self.skip_entry(indent, self.pos);
                if !self.next_line_in_block(indent)? {
                    return Ok(Node {
                        kind: NodeKind::Map(entries),
                        span: self.span_from(start),
                    });
                }
            }
        }
        Ok(Node {
            kind: NodeKind::Map(entries),
            span: self.span_from(start),
        })
    }

    /// 블록 맵의 항목 하나. 다음 내용 줄의 처음에서 끝난다.
    fn block_entry(
        &mut self,
        indent: usize,
        entries: &mut Vec<Entry>,
        seen: &mut HashSet<String>,
    ) -> R<()> {
        if self.starts("$$") {
            self.schema_block(indent)?;
        } else if self.starts("...") {
            self.pos += 3;
            let v = self.value()?;
            self.end_line()?;
            self.skip_blank_lines();
            entries.push(Entry::Spread(v));
        } else if self.peek_mark().is_some() {
            entries.push(self.mark_entry(Some(indent), seen)?);
        } else if self.at_let_key() {
            let start = self.pos;
            let key = self.key()?;
            self.check_dup(&key, seen)?;
            let span = self.span_from(start);
            self.skip_spaces();
            self.expect(b':', "':' 가 와야 합니다")?;
            let value = self.after_colon(indent, &key)?;
            entries.push(Entry::Let { span, value });
        } else {
            let key = self.key()?;
            self.check_dup(&key, seen)?;
            self.skip_spaces();
            self.expect(b':', "':' 가 와야 합니다")?;
            let value = self.after_colon(indent, &key)?;
            entries.push(Entry::Pair { key, value });
        }
        Ok(())
    }

    /// `키:` 다음: 같은 줄의 값, 또는 다음 줄부터 더 깊이 들여쓴 블록
    fn after_colon(&mut self, indent: usize, key: &Key) -> R<Node> {
        if self.rest_blank() {
            self.end_line()?;
            self.skip_blank_lines();
            let ls = self.pos;
            let ind = if self.eof() || self.is_doc_sep() {
                0
            } else {
                self.measure_indent()?
            };
            if ind <= indent {
                self.pos = ls;
                let at = match key {
                    Key::Name(_, s) => s.start,
                    Key::Computed(n) => n.span.start,
                };
                return self.soft_node(at, self.err(at, "값이 없습니다 (빈 값은 null 로 씁니다)"));
            }
            self.parse_block(ind)
        } else {
            let v = self.value()?;
            self.end_line()?;
            self.skip_blank_lines();
            Ok(v)
        }
    }

    fn parse_block_list(&mut self, indent: usize) -> R<Node> {
        let start = self.pos;
        let mut items = Vec::new();
        loop {
            self.pos += 1; // '-'
            let item = if self.rest_blank() {
                self.end_line()?;
                self.skip_blank_lines();
                let ls = self.pos;
                let ind = if self.eof() || self.is_doc_sep() {
                    0
                } else {
                    self.measure_indent()?
                };
                if ind <= indent {
                    self.pos = ls;
                    Item::Value(self.soft_node(ls, self.err(ls, "리스트 항목의 값이 없습니다"))?)
                } else {
                    Item::Value(self.parse_block(ind)?)
                }
            } else {
                let col = self.col();
                if self.starts("...") {
                    self.pos += 3;
                    let v = self.value()?;
                    self.end_line()?;
                    self.skip_blank_lines();
                    Item::Spread(v)
                } else if self.is_list_item() {
                    Item::Value(self.parse_block_list(col)?)
                } else if self.is_map_entry_start() {
                    Item::Value(self.parse_block_map(col)?)
                } else {
                    let v = self.value()?;
                    self.end_line()?;
                    self.skip_blank_lines();
                    Item::Value(v)
                }
            };
            items.push(item);
            if !self.next_line_in_block(indent)? {
                break;
            }
            while !self.is_list_item() {
                self.soft(self.err(self.pos, "리스트 항목(- …)이 와야 합니다"))?;
                self.skip_entry(indent, self.pos);
                if !self.next_line_in_block(indent)? {
                    return Ok(Node {
                        kind: NodeKind::List(items),
                        span: self.span_from(start),
                    });
                }
            }
        }
        Ok(Node {
            kind: NodeKind::List(items),
            span: self.span_from(start),
        })
    }

    /// 패치 파일에서 따옴표 없는 `let` 키 (패치 지역 변수 블록)
    fn at_let_key(&self) -> bool {
        self.patch && self.peek_word() == "let"
    }

    /// 패치의 표시 붙은 키. `indent` 가 있으면 블록 맵, 없으면 `{ }` 안.
    fn mark_entry(&mut self, indent: Option<usize>, seen: &mut HashSet<String>) -> R<Entry> {
        let start = self.pos;
        let mark = self.peek_mark().expect("표시를 확인한 뒤 부른다");
        self.pos += 1;
        let key = self.key()?;
        let Key::Name(name, _) = &key else {
            unreachable!("peek_mark 는 이름이나 따옴표 키 앞에서만 표시로 본다")
        };
        let name = name.clone();
        self.check_dup(&key, seen)?;
        let span = self.span_from(start);
        let value = if mark == Mark::Delete {
            if indent.is_some() {
                self.end_line()?;
                self.skip_blank_lines();
            }
            None
        } else {
            match indent {
                Some(indent) => {
                    self.skip_spaces();
                    self.expect(b':', "':' 가 와야 합니다")?;
                    Some(self.after_colon(indent, &key)?)
                }
                None => {
                    self.skip_ws_flow();
                    self.expect(b':', "':' 가 와야 합니다")?;
                    self.skip_ws_flow();
                    Some(self.value()?)
                }
            }
        };
        Ok(Entry::Mark {
            mark,
            key: name,
            span,
            value,
        })
    }

    fn check_dup(&mut self, key: &Key, seen: &mut HashSet<String>) -> R<()> {
        if let Key::Name(k, span) = key {
            if !seen.insert(k.clone()) {
                self.soft(self.err(span.start, format!("키 '{k}' 가 같은 맵에 두 번 있습니다")))?;
            }
        }
        Ok(())
    }

    // ── 값 ────────────────────────────────────────────────────

    fn key(&mut self) -> R<Key> {
        let start = self.pos;
        match self.peek() {
            Some(c) if is_ident_start(c) => {
                let k = self.ident().to_string();
                Ok(Key::Name(k, self.span_from(start)))
            }
            Some(b'"') => {
                let k = self.string()?;
                Ok(Key::Name(k, self.span_from(start)))
            }
            Some(b'(') => Ok(Key::Computed(self.paren()?)),
            Some(b'$') if self.starts("$$") => Err(self.err(self.pos, schema::TOP_ONLY)),
            _ => Err(self.err(self.pos, "키가 와야 합니다")),
        }
    }

    /// 값 하나. 호출 전에 앞 공백은 건너뛴 상태여야 한다.
    pub(crate) fn value(&mut self) -> R<Node> {
        let start = self.pos;
        let depth = self.depth;
        if depth > 0 && self.lenient() && self.flow_eof() {
            return self.soft_node(start, self.err(start, "값이 와야 합니다"));
        }
        match self.value_strict() {
            Err(e) if self.lenient() => {
                self.soft(e)?;
                self.depth = depth;
                self.skip_bad(start);
                Ok(Node {
                    kind: NodeKind::Invalid,
                    span: self.span_from(start),
                })
            }
            r => r,
        }
    }

    fn value_strict(&mut self) -> R<Node> {
        let start = self.pos;
        let kind = match self.peek() {
            None => return Err(self.err(self.pos, "값이 와야 합니다")),
            Some(b'{') => return self.flow_map(),
            Some(b'[') => return self.flow_list(),
            Some(b'(') => return self.sexpr(),
            Some(b'"') => NodeKind::Str(self.string()?),
            Some(b'@') => NodeKind::Ref(self.reference()?),
            Some(b'$') => {
                self.pos += 1;
                if !self.peek().is_some_and(is_ident_start) {
                    return Err(self.err(self.pos, "$ 다음에 이름이 와야 합니다"));
                }
                {
                    let name = self.ident().to_string();
                    NodeKind::Param {
                        name,
                        path: self.path_tail()?,
                    }
                }
            }
            Some(c) if c.is_ascii_digit() => self.number()?,
            Some(b'-') if self.peek_n(1).is_some_and(|c| c.is_ascii_digit()) => self.number()?,
            Some(c) if is_ident_start(c) => {
                let w = self.ident();
                match w {
                    "true" => NodeKind::Bool(true),
                    "false" => NodeKind::Bool(false),
                    "null" => NodeKind::Null,
                    "self" if !self.patch => {
                        return Err(
                            self.err(start, "self 는 패치 파일에서만 쓸 수 있습니다 (덮기 전 값)")
                        )
                    }
                    _ => NodeKind::Var {
                        name: w.to_string(),
                        path: self.path_tail()?,
                    },
                }
            }
            Some(b'.') if self.starts("...") => {
                return Err(self.err(
                    self.pos,
                    "펼치기(...)는 맵 항목이나 리스트 항목 자리에서만 쓸 수 있습니다",
                ))
            }
            _ => return Err(self.err(self.pos, "값이 와야 합니다")),
        };
        Ok(Node {
            kind,
            span: self.span_from(start),
        })
    }

    fn number(&mut self) -> R<NodeKind> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let mut float = false;
        if self.peek() == Some(b'.') && self.peek_n(1).is_some_and(|c| c.is_ascii_digit()) {
            float = true;
            self.pos += 1;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                float = true;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            } else {
                self.pos = save;
            }
        }
        if self.peek().is_some_and(is_ident_start)
            || self.peek() == Some(b'.') && self.peek_n(1) != Some(b'.')
        {
            return Err(self.err(self.pos, "숫자 바로 뒤에 다른 글자가 올 수 없습니다"));
        }
        let text = &self.src[start..self.pos];
        if float {
            text.parse::<f64>()
                .map(NodeKind::Float)
                .map_err(|_| self.err(start, "잘못된 숫자입니다"))
        } else {
            text.parse::<i64>()
                .map(NodeKind::Int)
                .map_err(|_| self.err(start, "정수 범위(i64)를 벗어났습니다"))
        }
    }

    fn string(&mut self) -> R<String> {
        let start = self.pos;
        if self.starts("\"\"\"") {
            self.pos += 3;
            let rest = &self.src[self.pos..];
            let end = rest
                .find("\"\"\"")
                .ok_or_else(|| self.err(start, "닫는 \"\"\" 가 없습니다"))?;
            let mut s = &rest[..end];
            if let Some(t) = s.strip_prefix("\r\n").or_else(|| s.strip_prefix('\n')) {
                s = t;
            }
            self.pos += end + 3;
            return Ok(s.to_string());
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.src[self.pos..].chars().next() else {
                return Err(self.err(start, "닫는 \" 가 없습니다"));
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\n' => {
                    return Err(self.err(
                        self.pos,
                        "문자열 안에서 줄을 바꿀 수 없습니다 (여러 줄은 \"\"\" … \"\"\")",
                    ))
                }
                '\\' => {
                    let esc_at = self.pos;
                    self.pos += 1;
                    let e = self
                        .peek()
                        .ok_or_else(|| self.err(esc_at, "잘못된 이스케이프입니다"))?;
                    self.pos += 1;
                    match e {
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'u' if self.peek() == Some(b'{') => {
                            let close = self.src[self.pos..]
                                .find('}')
                                .ok_or_else(|| self.err(esc_at, "\\u{…} 가 닫히지 않았습니다"))?;
                            let hex = &self.src[self.pos + 1..self.pos + close];
                            let ch = u32::from_str_radix(hex, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .ok_or_else(|| {
                                    self.err(esc_at, "잘못된 유니코드 이스케이프입니다")
                                })?;
                            out.push(ch);
                            self.pos += close + 1;
                        }
                        _ => {
                            return Err(self.err(
                                esc_at,
                                "잘못된 이스케이프입니다 (\\n \\t \\r \\\" \\\\ \\u{…})",
                            ))
                        }
                    }
                }
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn reference(&mut self) -> R<Ref> {
        let at = self.pos;
        self.pos += 1; // '@'
        if self.peek() == Some(b'@') {
            // @@레이블.경로: 다른 문서
            self.pos += 1;
            if !self.peek().is_some_and(is_ident_start) {
                return Err(self.err(at, "@@ 다음에 문서 레이블이 와야 합니다"));
            }
            let doc = self.ident().to_string();
            return Ok(Ref {
                doc: Some(doc),
                up: None,
                path: self.path_tail()?,
            });
        }
        let mut dots = 0;
        while self.peek() == Some(b'.') {
            dots += 1;
            self.pos += 1;
        }
        let up = if dots == 0 { None } else { Some(dots - 1) };
        let first = self
            .seg()
            .map_err(|_| self.err(at, "@ 다음에 참조 경로가 와야 합니다"))?;
        let mut path = vec![first];
        path.extend(self.path_tail()?);
        Ok(Ref {
            doc: None,
            up,
            path,
        })
    }

    fn seg(&mut self) -> R<Seg> {
        match self.peek() {
            Some(c) if is_ident_start(c) => Ok(Seg::Key(self.ident().to_string())),
            Some(c) if c.is_ascii_digit() => {
                let start = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
                self.src[start..self.pos]
                    .parse()
                    .map(Seg::Index)
                    .map_err(|_| self.err(start, "잘못된 인덱스입니다"))
            }
            Some(b'"') => Ok(Seg::Key(self.string()?)),
            _ => Err(self.err(self.pos, "경로 이름이 와야 합니다")),
        }
    }

    /// `.a.0."b"` 처럼 이어지는 경로
    fn path_tail(&mut self) -> R<Vec<Seg>> {
        let mut path = Vec::new();
        while self.peek() == Some(b'.')
            && self
                .peek_n(1)
                .is_some_and(|c| is_ident_start(c) || c.is_ascii_digit() || c == b'"')
        {
            self.pos += 1;
            path.push(self.seg()?);
        }
        // 쓰다 만 경로 `$theme.` 은 앞부분까지만 살린다
        if self.lenient() && self.peek() == Some(b'.') && self.peek_n(1) != Some(b'.') {
            self.pos += 1;
            self.soft(self.err(self.pos, "경로 이름이 와야 합니다"))?;
        }
        Ok(path)
    }

    /// 괄호 안의 항목들을 닫는 글자까지 읽는다. `item` 은 항목 하나를 읽는다.
    fn flow_items(
        &mut self,
        start: usize,
        close: u8,
        mut item: impl FnMut(&mut Self) -> R<()>,
    ) -> R<()> {
        self.depth += 1;
        loop {
            self.skip_ws_flow();
            if self.flow_eof() {
                let msg = format!("닫는 {} 가 없습니다", close as char);
                self.soft(self.err(start, msg))?;
                break;
            }
            if self.peek() == Some(close) {
                self.pos += 1;
                break;
            }
            let at = self.pos;
            if let Err(e) = item(self) {
                self.soft(e)?;
                if self.pos == at {
                    self.skip_bad(at);
                }
            }
            // 복구: 짝이 맞지 않는 닫는 괄호는 바깥 괄호의 것으로 본다
            if self.pos == at {
                if matches!(self.peek(), Some(b')' | b']' | b'}')) {
                    break;
                }
                self.pos += self.src[at..].chars().next().map_or(0, char::len_utf8);
            }
        }
        self.depth -= 1;
        Ok(())
    }

    fn flow_map(&mut self) -> R<Node> {
        let start = self.pos;
        self.pos += 1;
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        self.flow_items(start, b'}', |p| {
            entries.push(p.flow_entry(&mut seen)?);
            Ok(())
        })?;
        Ok(Node {
            kind: NodeKind::Map(entries),
            span: self.span_from(start),
        })
    }

    fn flow_entry(&mut self, seen: &mut HashSet<String>) -> R<Entry> {
        if self.starts("...") {
            self.pos += 3;
            return Ok(Entry::Spread(self.value()?));
        }
        if self.peek_mark().is_some() {
            return self.mark_entry(None, seen);
        }
        let is_let = self.at_let_key();
        let start = self.pos;
        let key = self.key()?;
        self.check_dup(&key, seen)?;
        let span = self.span_from(start);
        self.skip_ws_flow();
        let value = if self.peek() == Some(b':') {
            self.pos += 1;
            self.skip_ws_flow();
            self.value()?
        } else {
            self.soft_node(start, self.err(self.pos, "':' 가 와야 합니다"))?
        };
        Ok(if is_let {
            Entry::Let { span, value }
        } else {
            Entry::Pair { key, value }
        })
    }

    fn flow_list(&mut self) -> R<Node> {
        let start = self.pos;
        self.pos += 1;
        let mut items = Vec::new();
        self.flow_items(start, b']', |p| {
            items.push(if p.starts("...") {
                p.pos += 3;
                Item::Spread(p.value()?)
            } else {
                Item::Value(p.value()?)
            });
            Ok(())
        })?;
        Ok(Node {
            kind: NodeKind::List(items),
            span: self.span_from(start),
        })
    }

    // ── 식 ────────────────────────────────────────────────────

    fn op_symbol(&mut self) -> Option<&'static str> {
        for op in ["==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/"] {
            if self.starts(op) {
                self.pos += op.len();
                return Some(op);
            }
        }
        None
    }

    fn sexpr(&mut self) -> R<Node> {
        let start = self.pos;
        self.pos += 1; // '('
        self.skip_ws_flow();
        // 참조가 가리키는 함수 호출: (@_f a b)
        if self.peek() == Some(b'@') {
            let fstart = self.pos;
            let r = self.reference()?;
            let func = Node {
                kind: NodeKind::Ref(r),
                span: self.span_from(fstart),
            };
            let args = self.call_args(start)?;
            return Ok(Node {
                kind: NodeKind::Apply {
                    func: Box::new(func),
                    args,
                },
                span: self.span_from(start),
            });
        }
        let head: String = match self.peek() {
            Some(c) if is_ident_start(c) => self.ident().to_string(),
            _ => match self.op_symbol() {
                Some(op) => op.to_string(),
                None => {
                    return Err(self.err(
                        self.pos,
                        "식의 첫 자리에는 함수 이름이 와야 합니다 (리스트는 [ ] 로 씁니다)",
                    ))
                }
            },
        };
        if INFIX_HEADS.contains(&head.as_str()) {
            self.skip_ws_flow();
            if self.peek() == Some(b')') {
                return Err(self.err(self.pos, format!("({head} …) 안이 비어 있습니다")));
            }
            self.depth += 1;
            let e = self.infix(0)?;
            self.close_infix()?;
            self.depth -= 1;
            let span = self.span_from(start);
            return Ok(if head == "calc" {
                Node { kind: e.kind, span }
            } else {
                Node {
                    kind: NodeKind::Call {
                        head,
                        args: vec![e],
                    },
                    span,
                }
            });
        }
        if head == "match" {
            return self.match_expr(start);
        }
        let args = self.call_args(start)?;
        Ok(Node {
            kind: NodeKind::Call { head, args },
            span: self.span_from(start),
        })
    }

    /// `(match` 다음: `값 패턴 -> 식 … else -> 식)`
    fn match_expr(&mut self, start: usize) -> R<Node> {
        self.skip_ws_flow();
        if self.peek() == Some(b')') {
            return Err(self.err(start, "사용법: (match 값 패턴 -> 식 … else -> 식)"));
        }
        self.depth += 1;
        let value = Box::new(self.value()?);
        self.depth -= 1;
        let mut arms: Vec<Arm> = Vec::new();
        let mut seen = HashSet::new();
        self.flow_items(start, b')', |p| {
            let at = p.pos;
            if arms.last().is_some_and(|a| a.pattern.is_none()) {
                p.soft(p.err(at, "else 는 마지막 갈래여야 합니다"))?;
            }
            let pattern = if p.peek_word() == "else" {
                p.ident();
                None
            } else {
                let s = p.pattern()?;
                if p.pos == at {
                    return Err(p.err(at, "갈래가 와야 합니다: 패턴 -> 식"));
                }
                Some(s)
            };
            for s in pattern.iter().flat_map(|s| match &s.kind {
                SchemaKind::Union(all) => &all[..],
                _ => std::slice::from_ref(s),
            }) {
                if let SchemaKind::Literal(l) = &s.kind {
                    if !seen.insert(l.to_string()) {
                        p.soft(p.err(s.span.start, format!("{l} 갈래가 이미 있습니다")))?;
                    }
                }
            }
            p.skip_ws_flow();
            let body = if !p.starts("->") {
                let e = p.err(p.pos, "-> 가 와야 합니다: 패턴 -> 식");
                Some(p.soft_node(at, e)?)
            } else {
                p.pos += 2;
                p.skip_ws_flow();
                if p.peek() == Some(b'!') {
                    p.pos += 1;
                    None
                } else {
                    Some(p.value()?)
                }
            };
            arms.push(Arm { pattern, body });
            Ok(())
        })?;
        if arms.is_empty() {
            self.soft(self.err(start, "match 에는 갈래가 하나 이상 있어야 합니다"))?;
        }
        Ok(Node {
            kind: NodeKind::Match { value, arms },
            span: self.span_from(start),
        })
    }

    /// 함수 자리에 쓴 연산자: `(fold + 0 @xs)` 의 `+`
    fn operator_value(&mut self) -> Option<Node> {
        let start = self.pos;
        let op = self.op_symbol()?;
        let alone = matches!(
            self.peek(),
            None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b')' | b'#')
        );
        if !alone {
            self.pos = start;
            return None;
        }
        Some(Node {
            kind: NodeKind::Var {
                name: op.to_string(),
                path: Vec::new(),
            },
            span: self.span_from(start),
        })
    }

    /// 닫는 `)` 까지의 인자들
    fn call_args(&mut self, start: usize) -> R<Vec<Node>> {
        let mut args = Vec::new();
        self.flow_items(start, b')', |p| {
            args.push(match p.operator_value() {
                Some(op) => op,
                None => p.value()?,
            });
            Ok(())
        })?;
        Ok(args)
    }

    /// 중위식을 닫는 `)`
    fn close_infix(&mut self) -> R<()> {
        self.skip_ws_flow();
        if self.peek() == Some(b')') {
            self.pos += 1;
            return Ok(());
        }
        self.soft(self.err(self.pos, "연산자나 ')' 가 와야 합니다"))?;
        // 복구: 남은 내용을 건너뛰고 닫는 괄호를 찾는다
        while !self.flow_eof() && !matches!(self.peek(), Some(b')' | b']' | b'}')) {
            let at = self.pos;
            self.skip_bad(at);
            self.skip_ws_flow();
            if self.pos == at {
                self.pos += self.src[at..].chars().next().map_or(0, char::len_utf8);
            }
        }
        if self.peek() == Some(b')') {
            self.pos += 1;
        }
        Ok(())
    }

    fn peek_infix_op(&self) -> Option<(&'static str, usize)> {
        for op in ["==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/"] {
            if self.starts(op) {
                return Some((op, op.len()));
            }
        }
        match self.peek_word() {
            "and" => Some(("and", 3)),
            "or" => Some(("or", 2)),
            _ => None,
        }
    }

    fn call(head: &str, args: Vec<Node>, span: Span) -> Node {
        Node {
            kind: NodeKind::Call {
                head: head.to_string(),
                args,
            },
            span,
        }
    }

    /// 중위식 (Pratt). 공백 유무와 무관: `a+b` = `a + b` = `a +b`
    fn infix(&mut self, min_bp: u8) -> R<Node> {
        self.skip_ws_flow();
        let start = self.pos;
        if self.lenient() && self.flow_eof() {
            return self.soft_node(start, self.err(start, "피연산자가 와야 합니다"));
        }
        let mut lhs = match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                let r = self.infix(UNARY_BP)?;
                Self::call("-", vec![r], self.span_from(start))
            }
            Some(b'(') => self.paren()?,
            Some(c) if is_ident_start(c) => match self.peek_word() {
                "not" => {
                    self.pos += 3;
                    // not 은 비교보다 약하게 묶는다: not a == b → not (a == b)
                    let r = self.infix(NOT_BP)?;
                    Self::call("not", vec![r], self.span_from(start))
                }
                "and" | "or" => {
                    self.soft_node(start, self.err(self.pos, "피연산자가 와야 합니다"))?
                }
                _ => self.value()?,
            },
            Some(b'+' | b'*' | b'/' | b'=' | b'!' | b'<' | b'>' | b')') | None => {
                self.soft_node(start, self.err(self.pos, "피연산자가 와야 합니다"))?
            }
            _ => self.value()?,
        };
        loop {
            self.skip_ws_flow();
            let Some((op, len)) = self.peek_infix_op() else {
                break;
            };
            let (l, r) = binding_power(op);
            if l < min_bp {
                break;
            }
            self.pos += len;
            let rhs = self.infix(r)?;
            let span = Span {
                start: lhs.span.start,
                end: rhs.span.end,
                file: self.file,
            };
            lhs = Self::call(op, vec![lhs, rhs], span);
        }
        Ok(lhs)
    }

    /// `(fold + 0 @xs)` 처럼 연산자를 함수로 넘기는 호출인지 (읽지 않고 확인).
    /// 묶음 `(fold + 0)` 이면 값 하나로 끝난다.
    fn is_operator_call(&mut self) -> bool {
        let save = self.pos;
        let r = self.probe(|p| {
            p.pos += 1;
            p.skip_ws_flow();
            let at = p.pos;
            if !LIST_HEADS.contains(&p.ident()) {
                return false;
            }
            p.skip_ws_flow();
            if p.peek_infix_op().is_none() {
                return false;
            }
            p.pos = at;
            let _ = p.infix(0);
            p.skip_ws_flow();
            !matches!(p.peek(), None | Some(b')'))
        });
        self.pos = save;
        r
    }

    /// 중위식 안의 `(`: 묶음 괄호 `(a + b)` 인지 함수 호출 `(get x "k")` 인지 판단한다.
    /// 이름 다음에 연산자나 `)` 가 오면 묶음, 그 밖의 값이 오면 호출.
    fn paren(&mut self) -> R<Node> {
        let save = self.pos;
        self.pos += 1;
        self.skip_ws_flow();
        let is_call = match self.peek() {
            // (@_f a) 는 호출, (@a + 1) 은 묶음
            Some(b'@') => {
                let _ = self.reference();
                self.skip_ws_flow();
                match self.peek() {
                    None | Some(b')' | b'+' | b'*' | b'/' | b'=' | b'!' | b'<' | b'>') => false,
                    Some(b'-') => self.peek_n(1).is_some_and(|c| c.is_ascii_digit()),
                    Some(c) if is_ident_start(c) => !matches!(self.peek_word(), "and" | "or"),
                    _ => true,
                }
            }
            Some(c) if is_ident_start(c) => {
                let w = self.ident();
                if matches!(w, "and" | "or" | "not") {
                    false
                } else {
                    let _ = self.path_tail();
                    self.skip_ws_flow();
                    match self.peek() {
                        None | Some(b')' | b'+' | b'*' | b'/' | b'=' | b'!' | b'<' | b'>') => false,
                        Some(b'-') => self.peek_n(1).is_some_and(|c| c.is_ascii_digit()),
                        Some(c) if is_ident_start(c) => !matches!(self.peek_word(), "and" | "or"),
                        _ => true,
                    }
                }
            }
            _ => false,
        };
        self.pos = save;
        // (fold + 0 @xs): 묶음으로는 읽을 수 없고 함수 이름으로 시작하면 호출이다
        if is_call || self.is_operator_call() {
            return self.sexpr();
        }
        self.pos += 1;
        self.depth += 1;
        let e = self.infix(0)?;
        self.close_infix()?;
        self.depth -= 1;
        Ok(e)
    }
}
