//! DaUN 언어 서버: 오류 표시, 자동완성, 호버, 정의·참조 찾기, 문서 개요.

mod builtins;
mod cases;
mod complete;
mod ide;
mod index;
mod server;
mod show;
mod store;
mod text;
mod world;

pub use ide::Ide;
pub use server::run;
