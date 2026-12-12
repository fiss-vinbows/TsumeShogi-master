//! 詰将棋AI 探索エンジン。
//!
//! 画面から独立した、ルール・駒定義・合法手生成・詰み探索のライブラリ。
//! 同じコードを Windows 実行版（cli）と、将来の WebAssembly 版で共用する（仕様 15.2）。

pub mod clock;
pub mod fasthash;
pub mod movetext;
pub mod notation;
pub mod piece;
pub mod position;
pub mod problem;
pub mod sfen;
#[cfg(not(target_arch = "wasm32"))]
pub mod smallalloc;
pub mod solver;

// テストも実行版と同じメモリ管理で動かす
#[cfg(test)]
#[global_allocator]
static TEST_ALLOC: smallalloc::SmallAlloc = smallalloc::SmallAlloc;

#[cfg(test)]
mod refgen;
#[cfg(test)]
mod tests;
