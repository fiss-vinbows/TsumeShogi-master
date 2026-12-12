//! 作品検証（仕様 第11節・第12節、段階6）：基準手順（作意または比較手順）について、
//! 余詰・変同・基準より長い変化・最善最長の駒余りを調べる。
//!
//! 判定には手数の検証（solver::length）の探索を使い、記録は検査全体で共有する。
//! 基準手順の長さを L、基準手順の i 手目の直前の局面の残り手数を R = L - i とする。
//!
//! - 攻め方の局面（残り R 手）：基準以外の王手 m について、m の後が R-1 手以内に詰めば余詰。
//!   R = 1（最後の1手）のときは「最終手の別詰め」として区別する（仕様：一律に不成立としない）。
//! - 玉方の局面（残り R 手）：基準以外の応手 d（無駄合い除外の規則では無駄合いを除く）について、
//!   d の後が R-3 手以内に詰めば短い変化（問題なし）、ちょうど R-1 手なら同手数の変化
//!   （駒が余らなければ変同、余れば同手数駒余り）、R-1 手以内に詰まなければ基準より長く逃れる応手。
//! - 根：基準手順より短い強制詰みがあるか（L-2 手以内に詰むか）。最短手数の手順の駒余りも示す。
//!
//! 各項目は「発見」「検査完了（該当なし）」「未完了（上限で打ち切り）」を区別する。
//! 打ち切られた項目があれば、検査全体を完了とは表示しない（仕様 第11節）。
//! 同手数の変化の駒余りは、取り出した1手順についての結果であり、同手数の別の手順の駒余りは未確認。
//!
//! 独立した検査：検証の途中で探索が下した判定（r 手以内に詰むか、合駒が無駄合いか、最短手数）を
//! すべて記録し（QueryLog）、最後に探索とは別に実装した検査（solver::lencheck）で1件ずつ確かめる。
//! 余詰・変同・駒余りの集計は、確かめた判定の上で行う単純な処理なので作り直さない。

use crate::piece::Side;
use std::collections::{BTreeMap, HashMap};

use crate::position::{Ctx, Key, Move, Position};
use crate::solver::lencheck::{CheckOutcome, QueryChecker, QueryOutcome};
use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};

/// 探索が下した判定の記録（独立した検査で確かめる）。同じ判定は1件にまとめる。
#[derive(Default)]
pub(crate) struct QueryLog {
    /// （局面, 残り手数, 詰むか）
    mates: Vec<(Position, u32, bool)>,
    /// （玉方の手番の局面, 合駒, 残り手数, 無駄合いか）
    useless: Vec<(Position, Move, u32, bool)>,
    seen: std::collections::HashSet<(Key, u32, Option<Move>)>,
}

impl QueryLog {
    /// 局面 pos が r 手以内に詰むか（探索の判定を記録する。打ち切りは記録しない）。
    fn mates(&mut self, ls: &mut LengthSearch, pos: &mut Position, r: u32) -> Option<bool> {
        let v = ls.mates_within(pos, r);
        if let Some(b) = v {
            self.note(pos, r, b);
        }
        v
    }

    fn note(&mut self, pos: &Position, r: u32, b: bool) {
        if self.seen.insert((pos.key, r, None)) {
            self.mates.push((pos.clone(), r, b));
        }
    }

    /// 玉方の手番の局面 pos（残り r 手）で、合駒 m が無駄合いか。
    fn useless(&mut self, ls: &mut LengthSearch, pos: &mut Position, m: Move, r: u32) -> bool {
        let v = ls.useless_interpose(pos, m, r);
        if ls.abort_reason().is_none() && self.seen.insert((pos.key, r, Some(m))) {
            self.useless.push((pos.clone(), m, r, v));
        }
        v
    }

    /// 局面の最短手数（max 以下）。p 手なら「p 手以内に詰む」「p-2 手以内に詰まない」を記録する。
    fn exact_len(&mut self, ls: &mut LengthSearch, pos: &mut Position, max: u32) -> Option<u32> {
        let v = ls.exact_len(pos, max);
        if let Some(p) = v {
            self.note(pos, p, true);
            if p >= 2 {
                self.note(pos, p - 2, false);
            }
        }
        v
    }

    fn len(&self) -> usize {
        self.mates.len() + self.useless.len()
    }

    /// 記録した判定を独立した検査で確かめる。
    fn check(&self, ctx: &Ctx, ls: &mut LengthSearch, rule: MudaaiRule, max_seconds: Option<f64>) -> CheckOutcome {
        let mut qc = QueryChecker::new(ctx, rule, Some(ls), max_seconds);
        let yn = |b: bool| if b { "詰む" } else { "詰まない" };
        let debug = std::env::var_os("TSUME_DEBUG").is_some();
        let clock = crate::clock::Clock::start();
        for (pos, r, b) in &self.mates {
            let (t0, n0) = (clock.elapsed_seconds(), qc.nodes());
            let out = qc.confirm_mates(pos, *r, *b);
            if debug && clock.elapsed_seconds() - t0 >= 0.5 {
                eprintln!("[検査] {r}手以内に{}：{} 局面、{:.1} 秒", yn(*b), qc.nodes() - n0, clock.elapsed_seconds() - t0);
            }
            match out {
                QueryOutcome::Agree => {}
                QueryOutcome::Disagree => {
                    return CheckOutcome::Failed(format!("{r}手以内に{}（探索）が独立した検査と一致しない", yn(*b)))
                }
                QueryOutcome::Aborted(e) => return CheckOutcome::Incomplete(e),
            }
        }
        for (pos, m, r, b) in &self.useless {
            match qc.confirm_useless(pos, *m, *r, *b) {
                QueryOutcome::Agree => {}
                QueryOutcome::Disagree => {
                    let t = if *b { "無駄合い" } else { "無駄合いでない" };
                    return CheckOutcome::Failed(format!("合駒が{t}（探索）が独立した検査と一致しない"));
                }
                QueryOutcome::Aborted(e) => return CheckOutcome::Incomplete(e),
            }
        }
        CheckOutcome::Verified(qc.nodes())
    }
}

/// 見つかった事柄の種類。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindingKind {
    /// 基準手順より短い強制詰みがある（根の最短手数）
    ShorterMate,
    /// 余詰：基準以外の王手でも残り手数以内に詰む
    AltMate,
    /// 最終手の別詰め：最後の1手で基準以外の王手でも詰む
    AltFinalMate,
    /// 変同：基準と同手数の変化で、取り出した手順では駒が余らない
    SameLengthNoLeftover,
    /// 同手数駒余り：基準と同手数の変化で、取り出した手順では駒が余る
    SameLengthLeftover,
    /// 同手数の変化で、最善・最長の手順によって駒余りの有無が異なる
    SameLengthMixed,
    /// 基準より長く逃れる応手（基準手順の玉方の手が最長でない）
    LongerVariation,
    /// 基準手順の攻め方の手で、残り手数以内の詰みを確認できない
    ReferenceNotMate,
}

impl FindingKind {
    pub fn describe(&self) -> &'static str {
        match self {
            FindingKind::ShorterMate => "基準手順より短い詰み",
            FindingKind::AltMate => "余詰",
            FindingKind::AltFinalMate => "最終手の別詰め",
            FindingKind::SameLengthNoLeftover => "変同（同手数・駒余りなし）",
            FindingKind::SameLengthLeftover => "同手数駒余り",
            FindingKind::SameLengthMixed => "同手数（駒余りの有無は手順により異なる）",
            FindingKind::LongerVariation => "基準より長く逃れる応手",
            FindingKind::ReferenceNotMate => "基準手順の攻め方の手で詰みを確認できない",
        }
    }
}

/// 見つかった事柄。
#[derive(Clone, Debug)]
pub struct Finding {
    pub kind: FindingKind,
    /// 分岐した局面の手数（基準手順の何手目の直前か。0 は初形）
    pub ply: usize,
    /// 基準と違う指し手（根の短い詰みでは None）
    pub mv: Option<Move>,
    /// 分岐局面からの手順（取り出せた場合）
    pub line: Vec<Move>,
    /// 分岐局面からの手数（分かった場合）
    pub plies: Option<u32>,
    /// 手順の終局での攻め方の持ち駒（種類ごとの枚数。手順を取り出せた場合）
    pub hand_left: Option<Vec<u8>>,
    /// 同手数の変化について、分岐局面からの最善・最長の全手順の駒余り（列挙した場合）
    pub leftovers: Option<Leftovers>,
}

/// 駒余りの1つのパターンと、その例の手順。
#[derive(Clone, Debug)]
pub struct LeftoverPattern {
    /// 終局での攻め方の持ち駒（種類ごとの枚数）
    pub hand: Vec<u8>,
    /// この駒余りになる最善・最長の手順の例（列挙を始めた局面から）
    pub line: Vec<Move>,
}

/// 最善・最長（攻め方最短・玉方最長）の全手順の駒余りの列挙結果（仕様 第12節）。
#[derive(Clone, Debug)]
pub struct Leftovers {
    pub patterns: Vec<LeftoverPattern>,
    /// 全ての最善・最長手順を調べ終えたか（false なら、見つかったパターン以外がある可能性）
    pub complete: bool,
    /// 調べた局面の数
    pub positions: usize,
}

impl Leftovers {
    /// 駒が余らない手順があるか／余る手順があるか
    pub fn has_none_left(&self) -> bool {
        self.patterns.iter().any(|p| p.hand.iter().all(|&c| c == 0))
    }
    pub fn has_some_left(&self) -> bool {
        self.patterns.iter().any(|p| p.hand.iter().any(|&c| c > 0))
    }
}

/// 列挙の途中の記録：（局面の鍵, 残り手数）→ 駒余りのパターン → その局面で選んだ手（終局なら None）
type LeftMemo = HashMap<(Key, u32), Option<BTreeMap<Vec<u8>, Option<Move>>>>;

/// 局面 pos（最短手数 rest が確定していること）から、攻め方最短・玉方最長の全手順をたどり、
/// 終局の攻め方の持ち駒のパターンを集める。同じ局面は記録を使い回す。
/// 攻め方の手：rest-1 手以内に詰む王手。玉方の手：無駄合い（除外の規則）でなく、rest-3 手以内に詰まない応手。
/// max_positions を超えたら打ち切り、complete = false とする。
pub(crate) fn enumerate_leftovers(
    ls: &mut LengthSearch,
    log: &mut QueryLog,
    ctx: &Ctx,
    pos: &Position,
    rest: u32,
    max_positions: usize,
) -> Leftovers {
    let mut memo: LeftMemo = HashMap::new();
    let mut p = pos.clone();
    let top = left_rec(ls, log, ctx, &mut p, rest, &mut memo, max_positions);
    let positions = memo.len();
    let map = match top {
        Some(m) => m,
        None => return Leftovers { patterns: Vec::new(), complete: false, positions },
    };
    let mut patterns = Vec::new();
    for hand in map.keys() {
        // 例の手順：記録の「選んだ手」を、同じ駒余りのパターンが続く限りたどる
        let mut q = pos.clone();
        let mut r = rest;
        let mut line = Vec::new();
        while let Some(Some(m2)) = memo.get(&(q.key, r)).and_then(|x| x.as_ref()).and_then(|m| m.get(hand)) {
            let m2 = *m2;
            q.do_move(ctx, m2);
            line.push(m2);
            if r == 0 {
                break;
            }
            r -= 1;
        }
        patterns.push(LeftoverPattern { hand: hand.clone(), line });
    }
    Leftovers { patterns, complete: true, positions }
}

fn left_rec(
    ls: &mut LengthSearch,
    log: &mut QueryLog,
    ctx: &Ctx,
    pos: &mut Position,
    rest: u32,
    memo: &mut LeftMemo,
    max_positions: usize,
) -> Option<BTreeMap<Vec<u8>, Option<Move>>> {
    if let Some(v) = memo.get(&(pos.key, rest)) {
        return v.clone();
    }
    if memo.len() >= max_positions {
        return None;
    }
    let moves = pos.tsume_moves(ctx);
    let mut out: BTreeMap<Vec<u8>, Option<Move>> = BTreeMap::new();
    let mut failed = false;
    if pos.side_to_move == Side::Defender {
        for m in moves {
            if rest == 0 {
                break; // 残り0手：応手は無駄合いだけ（以下無駄合い）
            }
            if ls.is_interpose(pos, m) && log.useless(ls, pos, m, rest) {
                continue;
            }
            let mut child = pos.clone();
            child.do_move(ctx, m);
            if rest >= 3 {
                match log.mates(ls, &mut child, rest - 3) {
                    Some(true) => continue, // 短く詰む応手（最長でない）
                    Some(false) => {}
                    None => {
                        failed = true;
                        break;
                    }
                }
            }
            match left_rec(ls, log, ctx, &mut child, rest - 1, memo, max_positions) {
                Some(sub) => {
                    for h in sub.into_keys() {
                        out.entry(h).or_insert(Some(m));
                    }
                }
                None => {
                    failed = true;
                    break;
                }
            }
        }
        if !failed && out.is_empty() {
            // 終局（応手なし、または無駄合いだけ）
            out.insert(pos.hands[Side::Attacker.idx()].clone(), None);
        }
    } else {
        for m in moves {
            if rest == 0 {
                break;
            }
            let mut child = pos.clone();
            child.do_move(ctx, m);
            match log.mates(ls, &mut child, rest - 1) {
                Some(true) => match left_rec(ls, log, ctx, &mut child, rest - 1, memo, max_positions) {
                    Some(sub) => {
                        for h in sub.into_keys() {
                            out.entry(h).or_insert(Some(m));
                        }
                    }
                    None => {
                        failed = true;
                        break;
                    }
                },
                Some(false) => {}
                None => {
                    failed = true;
                    break;
                }
            }
        }
        if !failed && out.is_empty() {
            failed = true; // 最短手数が確定しているのに最善手がない（起こらないはず）
        }
    }
    let v = if failed { None } else { Some(out) };
    memo.insert((pos.key, rest), v.clone());
    v
}

/// 調べられなかった（上限で打ち切られた）項目。
#[derive(Clone, Debug)]
pub struct Unchecked {
    pub ply: usize,
    pub mv: Option<Move>,
}

/// 作品検証の結果。
#[derive(Clone, Debug)]
pub struct WorkReport {
    pub rule: MudaaiRule,
    /// 基準手順の長さ
    pub reference_len: usize,
    /// 基準手順の終局が詰みか（無駄合い除外の規則では以下無駄合いを含む）
    pub reference_ends_in_mate: bool,
    /// 根の最短手数（確認できた場合）
    pub shortest: Option<u32>,
    /// 最短手数の手順（攻め方最短・玉方最長。取り出せた場合）と終局の持ち駒
    pub shortest_line: Vec<Move>,
    pub shortest_hand_left: Option<Vec<u8>>,
    /// 最短手数での全ての最善・最長手順の駒余り（仕様 第12節）
    pub shortest_leftovers: Option<Leftovers>,
    pub findings: Vec<Finding>,
    pub unchecked: Vec<Unchecked>,
    /// 調べた分岐（指し手）の数
    pub checked_moves: usize,
    /// 打ち切りの理由（打ち切られていなければ None）
    pub abort_reason: Option<String>,
    /// 探索の判定の独立した検査の結果（検査した判定の数と結果）
    pub check: Option<(usize, CheckOutcome)>,
    pub nodes: u64,
    pub elapsed_seconds: f64,
}

impl WorkReport {
    /// 指定範囲（基準手順の全ての分岐）の検査を最後まで終えたか。
    pub fn completed(&self) -> bool {
        self.unchecked.is_empty() && self.abort_reason.is_none()
    }
}

/// 駒余りの列挙で調べる局面の上限（これを超えたら列挙は未完了とする）
const LEFTOVER_POSITIONS: usize = 200_000;

/// 手順を進めた終局の攻め方の持ち駒。
fn hand_after(ctx: &Ctx, from: &Position, line: &[Move]) -> Vec<u8> {
    let mut p = from.clone();
    for &m in line {
        p.do_move(ctx, m);
    }
    p.hands[Side::Attacker.idx()].clone()
}

/// 基準手順 reference（初形からの手順、攻め方から交互）について作品検証を行う。
pub fn verify_work(ctx: &Ctx, root: &Position, reference: &[Move], rule: MudaaiRule, limits: LengthLimits) -> WorkReport {
    let clock = crate::clock::Clock::start();
    let max_plies = limits.max_plies;
    // 独立した検査の時間枠は作品検証の上限秒数と同じ（作品検証は余詰がないことの確認などで、詰まないことの
    // 網羅的な確認が多く、60秒では足りない。終わらなければ「独立した検査は未完了」と表示する）
    let check_seconds = limits.max_seconds;
    let mut ls = LengthSearch::new(ctx, rule, limits);
    let mut log = QueryLog::default();
    let l = reference.len();
    let mut findings = Vec::new();
    let mut unchecked = Vec::new();
    let mut checked_moves = 0usize;

    // 基準手順の終局
    let mut end = root.clone();
    for &m in reference {
        end.do_move(ctx, m);
    }
    // 終局が詰みか：無駄合い除外の規則では、玉方の応手が無駄合いだけの局面（以下無駄合い）も詰み
    let reference_ends_in_mate =
        end.side_to_move == Side::Defender && (end.tsume_moves(ctx).is_empty() || log.mates(&mut ls, &mut end, 0) == Some(true));

    // 根：最短手数（基準手順の長さ以下で調べる）
    let mut rootp = root.clone();
    // 基準手順の長さ L より短い詰みがなければ（L-2 手以内に詰まなければ）最短は L。
    let shortest = if l == 0 {
        None
    } else if l >= 3 && log.mates(&mut ls, &mut rootp, l as u32 - 2) == Some(true) {
        log.exact_len(&mut ls, &mut rootp, l as u32 - 2)
    } else if ls.abort_reason().is_none() && log.mates(&mut ls, &mut rootp, l as u32) == Some(true) {
        Some(l as u32)
    } else if ls.abort_reason().is_none() {
        // 基準手順の長さでは詰まない（基準手順の玉方が最長でない）：上限まで最短手数を求める
        log.exact_len(&mut ls, &mut rootp, max_plies)
    } else {
        None
    };
    let (shortest_line, shortest_hand_left) = match shortest {
        Some(t) => {
            let (line, _) = ls.line_from(root, t);
            let hand = hand_after(ctx, root, &line);
            (line, Some(hand))
        }
        None => (Vec::new(), None),
    };
    if let Some(t) = shortest {
        if (t as usize) < l {
            findings.push(Finding {
                kind: FindingKind::ShorterMate,
                ply: 0,
                mv: None,
                line: shortest_line.clone(),
                plies: Some(t),
                hand_left: shortest_hand_left.clone(),
                leftovers: None,
            });
        }
    }

    // 基準手順に沿って各局面の分岐を調べる
    let mut pos = root.clone();
    for (i, &refm) in reference.iter().enumerate() {
        let r = (l - i) as u32; // この局面の残り手数（基準手順による）
        let moves = pos.tsume_moves(ctx);
        if pos.side_to_move == Side::Attacker {
            // 基準の手が残り手数以内に詰むか
            let mut child = pos.clone();
            child.do_move(ctx, refm);
            match log.mates(&mut ls, &mut child, r - 1) {
                Some(true) => {}
                Some(false) => findings.push(Finding {
                    kind: FindingKind::ReferenceNotMate,
                    ply: i,
                    mv: Some(refm),
                    line: Vec::new(),
                    plies: None,
                    hand_left: None,
                    leftovers: None,
                }),
                None => unchecked.push(Unchecked { ply: i, mv: Some(refm) }),
            }
            for m in moves.into_iter().filter(|&m| m != refm) {
                checked_moves += 1;
                let mut child = pos.clone();
                child.do_move(ctx, m);
                match log.mates(&mut ls, &mut child, r - 1) {
                    Some(true) => {
                        let plies = log.exact_len(&mut ls, &mut child, r - 1);
                        let (sub, _) = match plies {
                            Some(p) => ls.line_from(&child, p),
                            None => (Vec::new(), false),
                        };
                        let mut line = vec![m];
                        line.extend(sub);
                        let hand = if plies.is_some() { Some(hand_after(ctx, &pos, &line)) } else { None };
                        findings.push(Finding {
                            kind: if r == 1 { FindingKind::AltFinalMate } else { FindingKind::AltMate },
                            ply: i,
                            mv: Some(m),
                            line,
                            plies: plies.map(|p| p + 1),
                            hand_left: hand,
                            leftovers: None,
                        });
                    }
                    Some(false) => {}
                    None => unchecked.push(Unchecked { ply: i, mv: Some(m) }),
                }
            }
        } else {
            for m in moves.into_iter().filter(|&m| m != refm) {
                checked_moves += 1;
                if ls.is_interpose(&pos, m) && log.useless(&mut ls, &mut pos, m, r) {
                    continue; // 無駄合い（除外の規則）
                }
                if ls.abort_reason().is_some() {
                    unchecked.push(Unchecked { ply: i, mv: Some(m) });
                    continue;
                }
                let mut child = pos.clone();
                child.do_move(ctx, m);
                // R-3 手以内に詰めば短い変化
                let shorter = if r >= 3 { log.mates(&mut ls, &mut child, r - 3) } else { Some(false) };
                match shorter {
                    Some(true) => continue,
                    None => {
                        unchecked.push(Unchecked { ply: i, mv: Some(m) });
                        continue;
                    }
                    Some(false) => {}
                }
                match log.mates(&mut ls, &mut child, r - 1) {
                    Some(true) => {
                        // ちょうど R-1 手：同手数の変化
                        let (sub, _) = ls.line_from(&child, r - 1);
                        let mut line = vec![m];
                        line.extend(sub);
                        let hand = hand_after(ctx, &pos, &line);
                        let leftover = hand.iter().any(|&c| c > 0);
                        // 同手数の全ての最善・最長手順の駒余り（分岐の応手の後から）
                        let lo = enumerate_leftovers(&mut ls, &mut log, ctx, &child, r - 1, LEFTOVER_POSITIONS);
                        let kind = if lo.complete && lo.has_none_left() && lo.has_some_left() {
                            FindingKind::SameLengthMixed
                        } else if lo.complete && lo.has_none_left() {
                            FindingKind::SameLengthNoLeftover
                        } else if lo.complete {
                            FindingKind::SameLengthLeftover
                        } else if leftover {
                            FindingKind::SameLengthLeftover
                        } else {
                            FindingKind::SameLengthNoLeftover
                        };
                        findings.push(Finding {
                            kind,
                            ply: i,
                            mv: Some(m),
                            line,
                            plies: Some(r),
                            hand_left: Some(hand),
                            leftovers: Some(lo),
                        });
                    }
                    Some(false) => findings.push(Finding {
                        kind: FindingKind::LongerVariation,
                        ply: i,
                        mv: Some(m),
                        line: Vec::new(),
                        plies: None,
                        hand_left: None,
                        leftovers: None,
                    }),
                    None => unchecked.push(Unchecked { ply: i, mv: Some(m) }),
                }
            }
        }
        pos.do_move(ctx, refm);
    }
    // 最短手数での全ての最善・最長手順の駒余り
    let shortest_leftovers = match shortest {
        Some(t) if ls.abort_reason().is_none() => Some(enumerate_leftovers(&mut ls, &mut log, ctx, root, t, LEFTOVER_POSITIONS)),
        _ => None,
    };
    let abort_reason = ls.abort_reason();
    // 探索の判定を独立した検査で確かめる
    let check = Some((log.len(), log.check(ctx, &mut ls, rule, check_seconds)));
    WorkReport {
        rule,
        reference_len: l,
        reference_ends_in_mate,
        shortest: if abort_reason.is_none() { shortest } else { None },
        shortest_line,
        shortest_hand_left,
        shortest_leftovers,
        findings,
        unchecked,
        checked_moves,
        abort_reason,
        check,
        nodes: ls.nodes,
        elapsed_seconds: clock.elapsed_seconds(),
    }
}

/// 玉方の手番の局面 pos が「以下無駄合い」の詰みか：合法な応手があり、それが全て無駄合い（基準 v2）の合駒であるもの。
/// （応手がない本当の詰みは false。無駄合いを除く規則でだけ詰みとなる局面の判定に使う）
pub fn ends_with_mudaai_only(ctx: &Ctx, pos: &Position) -> bool {
    let mut p = pos.clone();
    if p.side_to_move != Side::Defender || p.tsume_moves(ctx).is_empty() {
        return false;
    }
    let lim = LengthLimits { max_plies: 0, max_seconds: Some(5.0), ..LengthLimits::default() };
    let mut ls = LengthSearch::new(ctx, MudaaiRule::Exclude, lim);
    ls.mates_within(&mut p, 0) == Some(true)
}
