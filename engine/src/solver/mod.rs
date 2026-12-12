//! 詰み探索。
//!
//! - dfpn：本番用の df-pn 探索（段階3の基本版）
//! - reference：小規模問題用の分かりやすい参照探索（df-pn の結果照合用）
//! - proof：証明木の抽出と、独立した再検査
//! - length：手数の検証（攻め方最短・玉方最長）
//! - work：作品検証（余詰・変同・最善最長の駒余り）
//!
//! 千日手の扱い：同一局面（盤面・双方の持ち駒・手番）が手順中に再び現れた時点で、
//! その攻め筋は詰みと認めない。同一局面を経由する詰みがあれば、経由しない詰みも
//! 必ず存在するため（同じ局面からは同じ手順を選べる）、問題全体の詰み／不詰の結論は
//! 「4回目の同一局面で千日手」とする規則と一致する。

pub mod dfpn;
pub mod lencheck;
pub mod length;
pub mod proof;
pub mod reference;
pub mod tt;
pub mod work;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::position::{Ctx, Move, Position};

/// 探索の上限。None は上限なし。
#[derive(Clone)]
pub struct Limits {
    pub max_nodes: Option<u64>,
    pub max_seconds: Option<f64>,
    /// 探索用メモリの上限（局面表の推定使用量）。ブラウザ全体の使用量とは区別する。
    pub max_memory_mib: Option<u64>,
    /// 手順の深さ（手数）の上限。超えた枝は「判定保留」として扱う。
    pub max_depth: u32,
    /// 外部からの停止要求。
    pub stop: Option<Arc<AtomicBool>>,
    /// 1+ε 法の ε。0 で通常の df-pn。
    pub epsilon: f64,
    /// 進行状況の通知先（一定の探索局面数ごとに呼ばれる）。
    pub progress: Option<Arc<dyn Fn(&Progress) + Send + Sync>>,
}

/// 探索の進行状況。完了割合は不明なため含めない（仕様 第8節）。
#[derive(Clone, Debug)]
pub struct Progress {
    pub nodes: u64,
    pub elapsed_seconds: f64,
    pub tt_entries: usize,
    pub max_depth: u32,
    pub root_pn: u64,
    pub root_dn: u64,
    pub gc_count: u32,
}

impl std::fmt::Debug for Limits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Limits")
            .field("max_nodes", &self.max_nodes)
            .field("max_seconds", &self.max_seconds)
            .field("max_memory_mib", &self.max_memory_mib)
            .field("max_depth", &self.max_depth)
            .field("epsilon", &self.epsilon)
            .finish()
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_nodes: None,
            max_seconds: None,
            max_memory_mib: None,
            max_depth: 2000,
            stop: None,
            epsilon: 0.25,
            progress: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    NodeLimit,
    TimeLimit,
    MemoryLimit,
    Stopped,
    /// 循環または深さ上限に依存した不詰しか得られず、不詰を断定できない。
    Inconclusive,
    /// 問題が探索の対応範囲外。
    Unsupported(String),
    /// 詰みを示す値は得られたが、証明木の抽出・検査に失敗した。
    ProofFailed(String),
}

impl StopReason {
    pub fn describe(&self) -> String {
        match self {
            StopReason::NodeLimit => "探索局面数の上限に到達".into(),
            StopReason::TimeLimit => "時間上限に到達".into(),
            StopReason::MemoryLimit => "メモリ上限に到達".into(),
            StopReason::Stopped => "利用者による停止".into(),
            StopReason::Inconclusive => {
                "不詰の候補だが、循環・深さ上限が関わり不詰の証拠を確認できない".into()
            }
            StopReason::Unsupported(s) => format!("対応範囲外：{s}"),
            StopReason::ProofFailed(s) => format!("証明の検査に失敗：{s}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// 詰み（証明木の検査済み）
    Mate,
    /// 不詰（不詰の証拠を検査済み）
    NoMate,
    /// 未解決。不詰と断定しない。
    Unknown(StopReason),
}

#[derive(Clone, Debug)]
pub struct SolveResult {
    pub status: Status,
    /// 表示用の手順。攻め方は証明済みの王手のうち調べた範囲で詰みまでが短い手（同じなら成）、
    /// 玉方は証明内で最長の応手を選ぶ。調べる範囲に上限があり、真の最短・最長ではない。
    /// 真の最短・最長は未確認（optimal_length_verified=false）。
    pub main_line: Vec<Move>,
    pub attacker_hand_at_end: Vec<u8>,
    pub optimal_length_verified: bool,
    /// 証明木に含まれる局面数（検査済みの場合）。
    pub proof_nodes: usize,
    pub nodes: u64,
    pub elapsed_seconds: f64,
    pub tt_entries: usize,
    /// 検査済みの証明（詰みの場合）。変化手順の表示に使う。
    pub proof: Option<std::sync::Arc<proof::ProofDag>>,
}

/// 本手順の改善で、未証明の王手を1つ追加で証明するときの探索局面数の上限。
const TRY_PROVE_BUDGET: u64 = 20_000;

/// 不詰の証拠を集めるとき、応手に不詰の記録がない玉方の局面を再探索する探索局面数の上限。
const TRY_DISPROVE_BUDGET: u64 = 100_000;

/// 不詰の証拠として集める局面数の上限。
const DISPROOF_NODE_LIMIT: usize = 5_000_000;

/// 問題を解く。局面は変更しない（内部で複製する）。
pub fn solve(ctx: &Ctx, root: &Position, limits: &Limits) -> SolveResult {
    let mut pos = root.clone();
    let mut s = dfpn::Dfpn::new(ctx, limits.clone());
    let status = s.search(&mut pos);
    #[cfg(feature = "search-profile")]
    if std::env::var_os("TSUME_PROFILE").is_some() {
        use std::sync::atomic::Ordering::Relaxed;
        eprintln!(
            "[計測] 探索 {:.2} 秒：手の生成 {:.2} 秒、子の参照 {:.2} 秒、攻め方局面 {}、玉方局面 {}、平均の子 {:.1}",
            s.elapsed(),
            dfpn::PROF_GEN.load(Relaxed) as f64 / 1e9,
            dfpn::PROF_INIT.load(Relaxed) as f64 / 1e9,
            dfpn::PROF_OR.load(Relaxed),
            dfpn::PROF_AND.load(Relaxed),
            dfpn::PROF_CHILD.load(Relaxed) as f64 / (dfpn::PROF_OR.load(Relaxed) + dfpn::PROF_AND.load(Relaxed)).max(1) as f64
        );
    }
    let nodes = s.nodes;
    let elapsed_seconds = s.elapsed();
    let tt_entries = s.tt_len();
    let mut result = SolveResult {
        status,
        main_line: Vec::new(),
        attacker_hand_at_end: Vec::new(),
        optimal_length_verified: false,
        proof_nodes: 0,
        nodes,
        elapsed_seconds,
        tt_entries,
        proof: None,
    };
    if result.status == Status::Mate {
        let mut pos = root.clone();
        match {
            // 取り出しの途中で追加の探索（成る手の証明）を行うため、RefCell で共有する
            let cell = std::cell::RefCell::new(&mut s);
            proof::extract(
                ctx,
                &mut pos,
                &|p| cell.borrow().is_proven(p),
                &|p| cell.borrow().proven_move(p),
                &|p| cell.borrow_mut().try_prove(&mut p.clone(), TRY_PROVE_BUDGET),
                limits.max_depth,
            )
        } {
            Ok(dag) => {
                let mut pos = root.clone();
                match proof::verify(ctx, &mut pos, &dag) {
                    Ok(n) => {
                        result.proof_nodes = n;
                        let mut pos = root.clone();
                        result.main_line = dag.main_line(ctx, &mut pos);
                        result.attacker_hand_at_end =
                            pos.hands[crate::piece::Side::Attacker.idx()].clone();
                        result.proof = Some(std::sync::Arc::new(dag));
                    }
                    Err(e) => result.status = Status::Unknown(StopReason::ProofFailed(e)),
                }
            }
            Err(e) => result.status = Status::Unknown(StopReason::ProofFailed(e)),
        }
    } else if result.status == Status::NoMate {
        let mut pos = root.clone();
        let cell = std::cell::RefCell::new(&mut s);
        match proof::verify_disproof(
            ctx,
            &mut pos,
            &|p| cell.borrow().is_disproven(p),
            &|p, path| cell.borrow_mut().try_disprove(&mut p.clone(), path, TRY_DISPROVE_BUDGET),
            DISPROOF_NODE_LIMIT,
        ) {
            Ok(n) => result.proof_nodes = n,
            Err(_) => result.status = Status::Unknown(StopReason::Inconclusive),
        }
    }
    result
}
