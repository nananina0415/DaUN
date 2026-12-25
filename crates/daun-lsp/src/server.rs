//! LSP 메시지를 받아 기능을 부른다. 요청은 온 순서대로 하나씩 처리한다.

use std::error::Error;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::notification::{self as note, Notification as _};
use lsp_types::request::{self as req, Request as _};
use lsp_types::*;
use serde_json::{from_value, json, to_value, Value};

use crate::ide::Ide;
use crate::text::{offset, path_uri, uri_path};

type Fallible<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// 입력이 이만큼 멈추면 오류를 다시 찾는다
const QUIET: Duration = Duration::from_millis(150);

pub fn run(conn: Connection) -> Fallible<()> {
    let caps = ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::FULL),
                save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                ..TextDocumentSyncOptions::default()
            },
        )),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some([".", "@", "$", "(", "\""].map(str::to_string).to_vec()),
            ..CompletionOptions::default()
        }),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
        references_provider: Some(OneOf::Left(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        ..ServerCapabilities::default()
    };
    let (id, params) = conn.initialize_start()?;
    let info = json!({ "name": "daun-lsp", "version": env!("CARGO_PKG_VERSION") });
    conn.initialize_finish(id, json!({ "capabilities": caps, "serverInfo": info }))?;
    let ide = Ide {
        roots: roots(&params),
        ..Ide::default()
    };
    let watch = "/capabilities/workspace/didChangeWatchedFiles/dynamicRegistration";
    if params.pointer(watch) == Some(&Value::Bool(true)) {
        let watcher = json!({ "watchers": [{ "globPattern": "**/*.daun" }] });
        let one = json!({ "id": "daun-files", "method": note::DidChangeWatchedFiles::METHOD, "registerOptions": watcher });
        conn.sender.send(Message::Request(Request::new(
            "daun-watch".to_string().into(),
            req::RegisterCapability::METHOD.into(),
            json!({ "registrations": [one] }),
        )))?;
    }
    Server { conn, ide }.serve()
}

/// 작업 폴더들
fn roots(params: &Value) -> Vec<String> {
    let folders = params["workspaceFolders"].as_array();
    let mut out: Vec<String> = folders
        .into_iter()
        .flatten()
        .filter_map(|f| uri_path(f["uri"].as_str()?))
        .collect();
    if out.is_empty() {
        out.extend(params["rootUri"].as_str().and_then(uri_path));
    }
    out
}

struct Server {
    conn: Connection,
    ide: Ide,
}

impl Server {
    fn serve(self) -> Fallible<()> {
        // 오류를 다시 찾을 시각
        let mut due: Option<Instant> = None;
        loop {
            let msg = match due {
                Some(t) => {
                    let left = t.saturating_duration_since(Instant::now());
                    match self.conn.receiver.recv_timeout(left) {
                        Ok(m) => m,
                        Err(e) if e.is_timeout() => {
                            due = None;
                            self.publish()?;
                            continue;
                        }
                        Err(_) => return Ok(()),
                    }
                }
                None => match self.conn.receiver.recv() {
                    Ok(m) => m,
                    Err(_) => return Ok(()),
                },
            };
            match msg {
                Message::Request(r) => {
                    if self.conn.handle_shutdown(&r)? {
                        return Ok(());
                    }
                    self.conn.sender.send(Message::Response(self.answer(r)))?;
                }
                Message::Notification(n) => {
                    if self.notified(n)? {
                        due = Some(Instant::now() + QUIET);
                    }
                }
                Message::Response(_) => {}
            }
        }
    }

    fn answer(&self, r: Request) -> Response {
        let id = r.id.clone();
        // 버그 하나로 서버가 꺼지지 않게 한다
        match catch_unwind(AssertUnwindSafe(|| self.request(r))) {
            Ok(Ok(Some(v))) => Response::new_ok(id, v),
            Ok(Ok(None)) => Response::new_err(
                id,
                ErrorCode::MethodNotFound as i32,
                "지원하지 않는 요청입니다".into(),
            ),
            Ok(Err(e)) => Response::new_err(id, ErrorCode::InvalidParams as i32, e.to_string()),
            Err(_) => Response::new_err(
                id,
                ErrorCode::InternalError as i32,
                "daun-lsp 내부 오류입니다".into(),
            ),
        }
    }

    /// 지원하지 않는 요청이면 `None`
    fn request(&self, r: Request) -> Fallible<Option<Value>> {
        let ide = &self.ide;
        Ok(Some(match r.method.as_str() {
            req::Completion::METHOD => {
                let p: CompletionParams = from_value(r.params)?;
                let items = match self.locate(&p.text_document_position) {
                    Some((path, at)) => ide.complete(&path, at),
                    None => Vec::new(),
                };
                to_value(items)?
            }
            req::HoverRequest::METHOD => {
                let p: HoverParams = from_value(r.params)?;
                let hover = self
                    .locate(&p.text_document_position_params)
                    .and_then(|(path, at)| ide.hover(&path, at))
                    .map(|(value, range)| Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value,
                        }),
                        range: Some(range),
                    });
                to_value(hover)?
            }
            req::GotoDefinition::METHOD | req::GotoTypeDefinition::METHOD => {
                let types = r.method == req::GotoTypeDefinition::METHOD;
                let p: GotoDefinitionParams = from_value(r.params)?;
                let found = match self.locate(&p.text_document_position_params) {
                    Some((path, at)) if types => ide.type_definition(&path, at),
                    Some((path, at)) => ide.definition(&path, at),
                    None => Vec::new(),
                };
                to_value(found)?
            }
            req::References::METHOD => {
                let p: ReferenceParams = from_value(r.params)?;
                let found = match self.locate(&p.text_document_position) {
                    Some((path, at)) => ide.references(&path, at, p.context.include_declaration),
                    None => Vec::new(),
                };
                to_value(found)?
            }
            req::DocumentSymbolRequest::METHOD => {
                let p: DocumentSymbolParams = from_value(r.params)?;
                let path = uri_path(p.text_document.uri.as_str());
                to_value(path.map_or_else(Vec::new, |p| ide.symbols(&p)))?
            }
            _ => return Ok(None),
        }))
    }

    /// (경로, 바이트 위치)
    fn locate(&self, p: &TextDocumentPositionParams) -> Option<(String, usize)> {
        let path = uri_path(p.text_document.uri.as_str())?;
        let file = self.ide.store.borrow().get(&path).ok()?;
        Some((path, offset(&file.src, p.position)))
    }

    /// 파일이 바뀌었으면 참
    fn notified(&self, n: Notification) -> Fallible<bool> {
        let mut store = self.ide.store.borrow_mut();
        match n.method.as_str() {
            note::DidOpenTextDocument::METHOD => {
                let p: DidOpenTextDocumentParams = from_value(n.params)?;
                if let Some(path) = uri_path(p.text_document.uri.as_str()) {
                    store.open(&path, p.text_document.text);
                }
            }
            note::DidChangeTextDocument::METHOD => {
                let p: DidChangeTextDocumentParams = from_value(n.params)?;
                let text = p.content_changes.into_iter().last().map(|c| c.text);
                if let (Some(path), Some(text)) = (uri_path(p.text_document.uri.as_str()), text) {
                    store.open(&path, text);
                }
            }
            note::DidCloseTextDocument::METHOD => {
                let p: DidCloseTextDocumentParams = from_value(n.params)?;
                if let Some(path) = uri_path(p.text_document.uri.as_str()) {
                    store.close(&path);
                    drop(store);
                    self.send(&path, Vec::new())?;
                }
            }
            note::DidSaveTextDocument::METHOD | note::DidChangeWatchedFiles::METHOD => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// 임포트한 파일이 바뀌면 다른 문서의 오류도 바뀌므로 열린 문서를 모두 다시 찾는다
    fn publish(&self) -> Fallible<()> {
        let open = self.ide.store.borrow().opened();
        for f in open {
            let found = catch_unwind(AssertUnwindSafe(|| self.ide.diagnostics(&f.path)));
            self.send(&f.path, found.unwrap_or_default())?;
        }
        Ok(())
    }

    fn send(&self, path: &str, diagnostics: Vec<Diagnostic>) -> Fallible<()> {
        let params = PublishDiagnosticsParams::new(path_uri(path), diagnostics, None);
        let n = Notification::new(note::PublishDiagnostics::METHOD.into(), params);
        Ok(self.conn.sender.send(Message::Notification(n))?)
    }
}
