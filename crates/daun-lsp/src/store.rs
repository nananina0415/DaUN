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
    /// 머리 줄에 `patch` 가 있으면 패치 파일로 읽는다
    pub fn new(path: &str, src: String) -> Self {
        let patch = daun::read_header(&src).is_ok_and(|h| h.patch);
        let (docs, errors) = if patch {
            match daun::parse_patch(&src) {
                Ok(d) => (d, Vec::new()),
                Err(e) => (Vec::new(), vec![e]),
            }
        } else {
            daun::parse_lenient(&src)
        };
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
        let file = File::new(path, src);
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
        let file = Rc::new(File::new(path, src));
        self.disk
            .borrow_mut()
            .insert(path.to_string(), (stamp, file.clone()));
        Ok(file)
    }
}

/// 모듈 파일을 두는 폴더 이름. `@이름` 은 임포트하는 파일에서 위로 올라가며 처음 찾은 `daun/이름.daun` 이다.
pub const MODULE_DIR: &str = "daun";

/// 임포트에 쓴 경로를 `base` 파일 기준으로 푼다. 찾지 못한 모듈은 `@이름` 그대로 둔다.
pub fn resolve(base: &str, path: &str) -> String {
    match path.strip_prefix('@') {
        Some(name) if !name.contains('/') => module_dirs(base)
            .map(|d| d.join(format!("{name}.daun")))
            .find(|p| p.is_file())
            .map_or_else(|| path.to_string(), |p| p.to_string_lossy().into_owned()),
        _ => daun::resolve_import(Some(base), path),
    }
}

/// `base` 파일에서 위로 올라가며 있는 모듈 폴더들 (가까운 것부터)
fn module_dirs(base: &str) -> impl Iterator<Item = std::path::PathBuf> + '_ {
    Path::new(base)
        .ancestors()
        .skip(1)
        .map(|d| d.join(MODULE_DIR))
        .filter(|d| d.is_dir())
}

/// `base` 에서 임포트할 수 있는 모듈 이름들 (가까운 폴더의 것이 앞선다)
pub fn modules(base: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in module_dirs(base) {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".daun")?.to_string()))
            .map(|n| format!("@{n}"))
            .filter(|n| !out.contains(n))
            .collect();
        names.sort();
        out.extend(names);
    }
    out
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
