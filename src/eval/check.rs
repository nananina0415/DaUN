//! 오류를 모두 모으는 검사 (에디터용).
//!
//! 앱이 넣는 값(플레이스홀더, 호스트 함수)은 없을 수 있다. 그 값이 필요한 계산은 `Error::unknown` 오류로
//! 끝내고 보고하지 않는다. 나머지 키는 하나씩 따로 계산하므로 한 곳의 오류가 다른 곳을 가리지 않는다.

use super::*;

/// 이만큼 계산하면 그만둔다. 입력할 때마다 검사하므로 오래 걸리면 안 된다.
const STEP_LIMIT: u32 = 1_000_000;

/// `Context::check` 의 결과
#[derive(Debug, Clone, Default)]
pub struct Checked {
    /// 찾은 오류들. `file` 은 오류가 난 파일이라 임포트한 파일일 수 있다.
    pub errors: Vec<Error>,
    /// 계산한 값들: 검사한 소스에서 그 값을 쓴 자리와 결과. 맵과 함수는 넣지 않는다.
    pub values: Vec<(Span, Value)>,
}

#[derive(Default)]
pub(super) struct Checking<'a> {
    steps: Cell<u32>,
    /// 옆의 값을 몰라 버려진 값들. 안쪽은 따로 검사한다.
    pending: RefCell<Vec<Val<'a>>>,
}

pub(crate) fn check_files<'a>(
    ctx: &Context,
    files: &[File<'a>],
    edges: &'a HashMap<(usize, String), usize>,
) -> Checked {
    let ev = Ev::new(ctx, files, edges, Some(Checking::default()));
    let mut out = Collector::default();
    if let Err(e) = ev.check_params(0) {
        out.error(e);
    }
    for i in ev.file_docs[0].clone() {
        match ev.doc_root(i, ev.docs[i].node.span) {
            Ok(v) => ev.visit(&v, &mut out),
            Err(e) => out.error(e),
        }
        for e in ev.doc_errors(i) {
            out.error(e);
        }
    }
    loop {
        let next = ev
            .checking
            .as_ref()
            .and_then(|c| c.pending.borrow_mut().pop());
        let Some(v) = next else { break };
        ev.visit(&v, &mut out);
    }
    out.checked
}

#[derive(Default)]
struct Collector {
    checked: Checked,
    /// 이미 본 맵 (참조로 여러 번 나올 수 있다)
    seen: HashSet<*const ()>,
}

impl Collector {
    fn error(&mut self, e: Error) {
        let same = |x: &Error| {
            (x.line, x.column, &x.file, &x.message) == (e.line, e.column, &e.file, &e.message)
        };
        if !e.unknown && !self.checked.errors.iter().any(same) {
            self.checked.errors.push(e);
        }
    }
}

impl<'a> Ev<'a, '_> {
    pub(super) fn unknown(&self, span: Span) -> Error {
        let mut e = self.err(span, "앱이 넣는 값이라 계산할 수 없습니다");
        e.unknown = true;
        e
    }

    /// 검사 중이면 계산량을 센다. `n`: 식이나 만든 항목의 수.
    pub(super) fn cost(&self, n: usize, span: Span) -> R<()> {
        if let Some(c) = &self.checking {
            let n = u32::try_from(n).unwrap_or(u32::MAX);
            c.steps.set(c.steps.get().saturating_add(n));
            if c.steps.get() > STEP_LIMIT {
                return Err(self.unknown(span));
            }
        }
        Ok(())
    }

    /// 여러 식을 계산한다. 검사 중이면 모르는 값이 있어도 나머지를 계산해 오류를 찾는다.
    pub(super) fn eval_all(
        &self,
        nodes: impl IntoIterator<Item = &'a Node>,
        env: &Env<'a>,
        cur: &Option<Rc<Obj<'a>>>,
    ) -> R<Vec<Val<'a>>> {
        let mut out = Vec::new();
        let mut unknown = None;
        for n in nodes {
            match self.eval(n, env, cur) {
                Ok(v) => out.push(v),
                Err(e) if e.unknown => unknown = Some(e),
                Err(e) => return Err(e),
            }
        }
        match (unknown, &self.checking) {
            (Some(e), Some(c)) => {
                c.pending.borrow_mut().extend(out);
                Err(e)
            }
            _ => Ok(out),
        }
    }

    /// 조건을 모를 때 갈래들을 모두 검사한다. 갈래에 오류가 있으면 그 오류를, 없으면 `e` 를 돌려준다.
    pub(super) fn check_branches(
        &self,
        e: Error,
        nodes: impl IntoIterator<Item = &'a Node>,
        env: &Env<'a>,
        cur: &Option<Rc<Obj<'a>>>,
    ) -> Error {
        if !e.unknown {
            return e;
        }
        match self.eval_all(nodes, env, cur) {
            Err(inner) if !inner.unknown => inner,
            Ok(vals) => {
                if let Some(c) = &self.checking {
                    c.pending.borrow_mut().extend(vals);
                }
                e
            }
            Err(_) => e,
        }
    }

    /// 값 안의 모든 키를 계산해 본다
    fn visit(&self, v: &Val<'a>, out: &mut Collector) {
        // 같은 리스트를 겹쳐 담은 값은 펼치면 아주 클 수 있다
        if self.cost(1, Span::default()).is_err() {
            return;
        }
        match v {
            Val::List(l) => l.iter().for_each(|x| self.visit(x, out)),
            Val::Map(MapRef::Strict(m)) => m.iter().for_each(|(_, x)| self.visit(x, out)),
            Val::Map(MapRef::Lazy(o)) => {
                // 임포트한 파일은 그 파일을 열었을 때 검사한다
                if self.docs[o.doc].file != 0 || !out.seen.insert(Rc::as_ptr(o).cast()) {
                    return;
                }
                for (i, e) in o.entries.iter().enumerate() {
                    let v = match e {
                        Entry::Pair {
                            key: Key::Name(k, at),
                            value,
                        } => self
                            .obj_get(o, k, *at)
                            .map(|v| v.map(|v| (v, Some(value.span)))),
                        Entry::Pair {
                            key: Key::Computed(n),
                            ..
                        } => self.obj_dyn(o, i).and_then(|d| match d {
                            Dyn::Key(k) => self.obj_val(o, i, &k, n.span).map(|v| Some((v, None))),
                            Dyn::Spread(_) => Ok(None),
                        }),
                        Entry::Spread(_) => self.obj_dyn(o, i).map(|d| match d {
                            Dyn::Spread(Some(m)) => Some((Val::Map(m), None)),
                            _ => None,
                        }),
                        _ => Ok(None),
                    };
                    match v {
                        Ok(Some((v, at))) => {
                            if let (Some(at), Some(x)) = (at, self.plain(&v)) {
                                out.checked.values.push((at, x));
                            }
                            self.visit(&v, out);
                        }
                        Ok(None) => {}
                        Err(e) => out.error(e),
                    }
                }
            }
            _ => {}
        }
    }

    /// 보여 주기 좋은 값: 스칼라와 짧은 스칼라 리스트
    fn plain(&self, v: &Val<'a>) -> Option<Value> {
        match v {
            Val::Map(_) | Val::Fn(_) | Val::None => None,
            Val::List(l) => {
                let flat = l
                    .iter()
                    .all(|x| !matches!(x, Val::List(_) | Val::Map(_) | Val::Fn(_)));
                if flat && l.len() <= 20 {
                    self.to_value(v).ok()
                } else {
                    None
                }
            }
            _ => self.to_value(v).ok(),
        }
    }
}
