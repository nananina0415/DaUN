//! 파일 저장소. 에디터에 열린 내용이 디스크보다 우선한다.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::SystemTime;

use daun::ast::Document;
use daun::Error;

pub struct File {
    pub path: String,
    pub src: String,
    pub docs: Vec<Document>,
    pub errors: Vec<Error>,
    /// 패치 파일. 원본을 알 수 없으므로 값은 검사하지 않는다.
    pub patch: bool,
}

impl File {
    /// `was_patch`: 고치기 전에 패치 파일이었는지. 쓰다 만 상태에서도 패치로 계속 읽는다.
    pub fn new(path: &str, src: String, was_patch: bool) -> Self {
        let (mut docs, mut errors) = daun::parse_lenient(&src);
        let mut patch = false;
        if !errors.is_empty() {
            match daun::parse_patch(&src) {
                Ok(d) => {
                    patch = true;
                    docs = d;
                    errors.clear();
                }
                Err(e) if was_patch => {
                    patch = true;
                    errors = vec![e];
                }
                Err(_) => {}
            }
        }
        File {
            path: path.to_string(),
            src,
            docs,
            errors,
            patch,
        }
    }
}

type Stamp = (Option<SystemTime>, u64);

#[derive(Default)]
pub struct Store {
    open: HashMap<String, Rc<File>>,
    disk: RefCell<HashMap<String, (Stamp, Rc<File>)>>,
}

impl Store {
    pub fn open(&mut self, path: &str, src: String) {
        let was_patch = self.open.get(path).is_some_and(|f| f.patch);
        let file = File::new(path, src, was_patch);
        self.open.insert(path.to_string(), Rc::new(file));
    }

    pub fn close(&mut self, path: &str) {
        self.open.remove(path);
    }

    pub fn opened(&self) -> Vec<Rc<File>> {
        self.open.values().cloned().collect()
    }

    pub fn get(&self, path: &str) -> Result<Rc<File>, String> {
        if let Some(f) = self.open.get(path) {
            return Ok(f.clone());
        }
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        let stamp = (meta.modified().ok(), meta.len());
        if let Some((s, f)) = self.disk.borrow().get(path) {
            if *s == stamp {
                return Ok(f.clone());
            }
        }
        let src = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let file = Rc::new(File::new(path, src, false));
        self.disk
            .borrow_mut()
            .insert(path.to_string(), (stamp, file.clone()));
        Ok(file)
    }
}

/// 한 번에 찾아볼 파일 수
const MAX_FILES: usize = 5000;
/// 한 번에 훑을 폴더 수. 홈 폴더처럼 큰 곳을 열어도 끝나게 한다.
const MAX_DIRS: usize = 20_000;

/// 폴더들 아래의 `.daun` 파일. 숨은 폴더와 빌드 결과는 건너뛴다.
pub fn scan(roots: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut dirs: std::collections::VecDeque<_> =
        roots.iter().map(|r| Path::new(r).to_path_buf()).collect();
    let mut visited = 0;
    while let Some(dir) = dirs.pop_front() {
        visited += 1;
        if visited > MAX_DIRS || out.len() >= MAX_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            // 심볼릭 링크는 따라가지 않으므로 끝없이 돌지 않는다
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if !name.starts_with('.') && name != "target" && name != "node_modules" {
                    dirs.push_back(e.path());
                }
            } else if name.ends_with(".daun") {
                let path = e.path().to_string_lossy().into_owned();
                if seen.insert(path.clone()) {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}
