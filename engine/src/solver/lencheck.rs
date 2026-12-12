//! 手数の検証の結果の独立した検査。
//!
//! 手数の検証（solver::length）が「最短 T 手（攻め方最短・玉方最長）」と確定した結果を、
//! 探索とは別に実装した単純な深さ優先の検査で確かめる。
//!   上限：初形が T 手以内に詰む（攻め方の手を1つ選び、玉方の全ての応手に詰みを示す）。
//!   下限：T-2 手以内には詰まない（攻め方の全ての王手に、逃れる応手を1つ示す）。
//!
//! 独立性：
//! - 探索の df-pn・記録の表・証明駒・二重カウント対策などは使わない。
//! - 無駄合い除外（基準 v2）の判定と、千日手（手順上の局面へ戻る手は詰みと認めない）の扱いは、
//!   ここで定義どおりに実装し直す。
//! - 探索の記録は「どの手から試すか」のヒントとしてだけ使い、結論は信用しない。
//! - 証明書：探索の記録から手が分からないときは、探索にその場で求めさせる。
//!   上限の検査では攻め方の局面の詰む王手（Hints::attack_certificate）、
//!   下限の検査では玉方の局面の逃れの応手（Hints::escape_certificate）。
//!   探索の結論は経路に依存する記録や整理で失われることが多く、記録だけでは検査器が手探りになって
//!   局面数が爆発するため。受け取った手は信用せず、その先をすべてここで調べて確かめる
//!   （誤っていれば他の手を自分で探す）。
//! - 合法手の生成は Position::tsume_moves を使う（参照実装との一致はテストで確認している）。
//!
//! 記録：手数ごとの結論を自分で記録する（r 手以内に詰めば r 以上でも詰む、r 手以内に詰まなければ
//! r 以下でも詰まない）。詰まない結論のうち千日手に依存したものは記録しない。
//! 持ち駒の優越関係は使わない（単純さを優先）。

use std::collections::{HashMap, HashSet};

use crate::clock::Clock;
use crate::piece::Side;
use crate::position::{sq_file, sq_rank, Ctx, Key, Move, Position, Square};
use crate::solver::length::MudaaiRule;

/// 検査の順番のヒント（結論は信用しない）。
pub trait Hints {
    /// 攻め方の手番の局面（残り r 手）で、r 手以内に詰みそうな王手。
    fn attack_hint(&mut self, pos: &mut Position, r: u32) -> Option<Move>;
    /// 玉方の手番の局面（残り r 手）で、r 手以内に詰まなそうな応手（記録から分かるもの）。
    fn escape_hint(&mut self, pos: &mut Position, r: u32) -> Option<Move>;
    /// 証明書：玉方の手番の局面（残り r 手）で、記録から分からないときに探索して求めた
    /// r 手以内に詰まない応手。下限の検査でだけ使う。
    fn escape_certificate(&mut self, _pos: &mut Position, _r: u32) -> Option<Move> {
        None
    }
    /// 局面（手番に応じて攻め方／玉方）が r 手以内に詰むと探索が示せるか（調べる順番にだけ使う）。
    /// search が真なら、記録で分からないときに探索して求める（証明書）。
    fn proven(&mut self, _pos: &mut Position, _r: u32, _search: bool) -> bool {
        false
    }
    /// 証明書：攻め方の手番の局面（残り r 手）で、記録から分からないときに探索して求めた
    /// r 手以内に詰む王手。上限の検査でだけ使う。
    fn attack_certificate(&mut self, _pos: &mut Position, _r: u32) -> Option<Move> {
        None
    }
}

/// 証明書を求める残り手数の下限。これより短い局面は検査器が自分で探す方が速い。
const CERT_MIN_PLIES: u32 = 8;

/// 下限の検査で、逃れの応手を枠を広げながら試す残り手数の下限と、最初の枠（局面数）。
fn round_min() -> u32 {
    static V: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var("TSUME_RMIN").ok().and_then(|v| v.parse().ok()).unwrap_or(30))
}
fn round_base() -> u64 {
    static V: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var("TSUME_RB").ok().and_then(|v| v.parse().ok()).unwrap_or(2000))
}

/// 検査の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    /// 上限・下限とも独立した検査で確かめた（調べた局面の数）
    Verified(u64),
    /// 検査で結果と矛盾した（理由）
    Failed(String),
    /// 上限（局面数・時間）に達して検査を終えられなかった（理由）
    Incomplete(String),
}

impl CheckOutcome {
    pub fn describe(&self) -> String {
        match self {
            CheckOutcome::Verified(n) => format!("独立した検査済み（{n} 局面）"),
            CheckOutcome::Failed(s) => format!("独立した検査で不一致：{s}"),
            CheckOutcome::Incomplete(s) => format!("独立した検査は未完了（{s}）"),
        }
    }
}

struct Checker<'a, 'h> {
    ctx: &'a Ctx,
    rule: MudaaiRule,
    hints: Option<&'h mut dyn Hints>,
    /// 下限（詰まないこと）の検査中か。証明書はこのときだけ求める。
    lower: bool,
    /// 探索に求めた証明書（詰む王手・逃れの応手）の数
    certs: u64,
    /// 盤面と手番の鍵 → 確かめた結論の一覧（攻め方の持駒, 手数, 詰むか）。
    /// 詰む：持駒がそれ以上・手数がそれ以上でも詰む。詰まない（千日手に依存しないもの）：持駒がそれ以下・
    /// 手数がそれ以下でも詰まない（持駒の優越関係。攻め方の持駒が多いほど玉方の持駒は少なく、攻め方に有利）。
    memo: HashMap<Key, Vec<(Vec<u8>, u32, bool)>>,
    path: Vec<Key>,
    path_set: HashSet<Key>,
    nodes: u64,
    max_nodes: u64,
    max_seconds: Option<f64>,
    /// 外部からの中止の指示（USI の stop など）
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    dbg_skip: u64,
    /// 局所の局面数の上限（下限の検査で、玉方の応手を枠を広げながら試すときに使う）。
    /// 超えたら打ち切るが aborted は立てない（呼び出し側が別の応手を試す）
    local_limit: u64,
    clock: Clock,
    aborted: Option<String>,
}

/// 検査の途中結果：Some((詰むか, 依存))。依存は、詰まない結論が千日手で依存した手順上の局面のうち
/// 最も手前のものの位置（NODEP なら依存なし）。None は打ち切り。
type Res = Option<(bool, usize)>;

/// 千日手に依存しない
const NODEP: usize = usize::MAX;

impl Checker<'_, '_> {
    fn over_limit(&mut self) -> bool {
        if self.aborted.is_some() {
            return true;
        }
        self.nodes += 1;
        if self.nodes > self.local_limit {
            return true;
        }
        if self.nodes > self.max_nodes {
            self.aborted = Some("局面数の上限".into());
        } else if self.nodes % 4096 == 0 {
            if std::env::var_os("TSUME_DEBUG").is_some() && self.nodes % (1 << 20) == 0 {
                let memo: usize = self.memo.values().map(|l| l.len()).sum();
                eprintln!("[検査] {} 局面、記録 {}、記録しなかった千日手依存 {}、手順の深さ {}、証明書 {} 件、{:.1} 秒", self.nodes, memo, self.dbg_skip, self.path.len(), self.certs, self.clock.elapsed_seconds());
            }
            if let Some(t) = self.max_seconds {
                if self.clock.elapsed_seconds() >= t {
                    self.aborted = Some("時間の上限".into());
                }
            }
            if self.stop.as_ref().map_or(false, |c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                self.aborted = Some(crate::solver::length::STOPPED.into());
            }
        }
        self.aborted.is_some()
    }

    fn memo(&self, pos: &Position, r: u32) -> Option<bool> {
        let list = self.memo.get(&pos.board_key())?;
        let h = &pos.hands[Side::Attacker.idx()];
        let le = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(x, y)| x <= y);
        for (eh, er, mate) in list {
            if *mate && *er <= r && le(eh, h) {
                return Some(true);
            }
            if !*mate && r <= *er && le(h, eh) {
                return Some(false);
            }
        }
        None
    }

    fn remember(&mut self, pos: &Position, r: u32, mate: bool, dep: usize) {
        if !mate && dep != NODEP {
            self.dbg_skip += 1;
            return; // 千日手に依存した「詰まない」は記録しない
        }
        let h = pos.hands[Side::Attacker.idx()].clone();
        let list = self.memo.entry(pos.board_key()).or_default();
        let le = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(x, y)| x <= y);
        // 新しい結論に含まれる（弱い）記録は消す
        list.retain(|(eh, er, m)| {
            if *m != mate {
                return true;
            }
            if mate { !(r <= *er && le(&h, eh)) } else { !(*er <= r && le(eh, &h)) }
        });
        list.push((h, r, mate));
    }

    /// 手順上にあればその位置（手前から数えて最初のもの）
    fn path_index(&self, k: Key) -> Option<usize> {
        if self.path_set.contains(&k) {
            self.path.iter().position(|&x| x == k)
        } else {
            None
        }
    }

    fn push(&mut self, k: Key) {
        self.path.push(k);
        self.path_set.insert(k);
    }

    fn pop(&mut self) {
        if let Some(k) = self.path.pop() {
            if !self.path.contains(&k) {
                self.path_set.remove(&k);
            }
        }
    }

    /// 局面（手番に応じて攻め方／玉方）が r 手以内に詰むか。
    fn mates(&mut self, pos: &mut Position, r: u32) -> Res {
        if pos.side_to_move == Side::Attacker {
            self.attack(pos, r)
        } else {
            self.defend(pos, r)
        }
    }

    /// 攻め方の手番：r 手以内に詰む王手があるか。
    fn attack(&mut self, pos: &mut Position, r: u32) -> Res {
        if r == 0 {
            return Some((false, NODEP));
        }
        if let Some(v) = self.memo(pos, r) {
            return Some((v, NODEP));
        }
        if self.over_limit() {
            return None;
        }
        let ctx = self.ctx;
        let mut moves = pos.tsume_moves(ctx);
        let mut hint = self.hints.as_mut().and_then(|h| h.attack_hint(pos, r));
        if hint.is_none() && !self.lower && r >= CERT_MIN_PLIES {
            // 上限の検査で、詰む王手が記録から分からない：探索に求めさせる（証明書）
            hint = self.hints.as_mut().and_then(|h| h.attack_certificate(pos, r));
            if hint.is_some() {
                self.certs += 1;
            }
        }
        if let Some(h) = hint {
            if let Some(i) = moves.iter().position(|&m| m == h) {
                moves.swap(0, i);
            }
        }
        let key = pos.key;
        let me = self.path.len();
        self.push(key);
        let mut dep = NODEP;
        let mut result = Some((false, NODEP));
        for m in moves {
            let u = pos.do_move(ctx, m);
            let v = match self.path_index(pos.key) {
                // 手順上の局面へ戻る王手は詰みと認めない（千日手）
                Some(i) => Some((false, i)),
                None => self.defend(pos, r - 1),
            };
            pos.undo_move(m, u);
            match v {
                None => {
                    result = None;
                    break;
                }
                Some((true, _)) => {
                    result = Some((true, NODEP));
                    break;
                }
                Some((false, d)) => dep = dep.min(d),
            }
        }
        self.pop();
        let (mate, _) = result?;
        // 自分自身（とそれより後）への戻りだけに依存した反証は、どの経路でも成り立つ
        let dep = if mate || dep >= me { NODEP } else { dep };
        self.remember(pos, r, mate, dep);
        Some((mate, dep))
    }

    /// 玉方の手番：r 手以内に詰むか（全ての応手が詰むか）。
    fn defend(&mut self, pos: &mut Position, r: u32) -> Res {
        let ctx = self.ctx;
        let mut moves = pos.tsume_moves(ctx);
        if moves.is_empty() {
            return Some((true, NODEP)); // 詰み
        }
        if r == 0 {
            // 残り0手：合駒以外の応手（無駄合い込みなら合駒も）があれば逃れ。記録せずにその場で決める
            let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
            if moves.iter().any(|m| !(m.from.is_none() && block & (1u128 << m.to) != 0)) {
                self.nodes += 1;
                return Some((false, NODEP));
            }
        }
        if let Some(v) = self.memo(pos, r) {
            return Some((v, NODEP));
        }
        if self.over_limit() {
            return None;
        }
        let mut hint = self.hints.as_mut().and_then(|h| h.escape_hint(pos, r));
        if hint.is_none() && self.lower && r >= CERT_MIN_PLIES {
            // 下限の検査で、逃れの応手が記録から分からない：探索に求めさせる（証明書）
            hint = self.hints.as_mut().and_then(|h| h.escape_certificate(pos, r));
            if hint.is_some() {
                self.certs += 1;
            }
        }
        if let Some(h) = hint {
            if let Some(i) = moves.iter().position(|&m| m == h) {
                moves.swap(0, i);
            }
        }
        let key = pos.key;
        let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
        if r >= 1 {
            // 手順上の局面へ戻る応手（合駒以外）があれば、それだけで逃れ（千日手）。先に探す。
            for &m in &moves {
                if m.from.is_none() && block & (1u128 << m.to) != 0 {
                    continue;
                }
                let u = pos.do_move(ctx, m);
                let hit = self.path_index(pos.key);
                pos.undo_move(m, u);
                if let Some(i) = hit {
                    return Some((false, i));
                }
            }
        }
        let me = self.path.len();
        self.push(key);
        let result = if self.lower && r >= round_min() {
            self.defend_rounds(pos, moves, r, block)
        } else {
            let mut result = Some((true, NODEP));
            for m in moves {
                match self.reply(pos, m, r, block) {
                    None => {
                        result = None;
                        break;
                    }
                    Some((true, _)) => {}
                    Some((false, d)) => {
                        result = Some((false, d));
                        break;
                    }
                }
            }
            result
        };
        self.pop();
        let (mate, dep) = result?;
        let dep = if mate || dep >= me { NODEP } else { dep };
        self.remember(pos, r, mate, dep);
        Some((mate, dep))
    }

    /// 玉方の手番の局面（残り r 手）で応手 m を調べる。Some((true, _)) はこの応手では逃れられない
    /// （r-1 手以内に詰む、または無駄合い）、Some((false, 依存)) は逃れ、None は打ち切り。
    fn reply(&mut self, pos: &mut Position, m: Move, r: u32, block: u128) -> Res {
        let ctx = self.ctx;
        let interpose = m.from.is_none() && block & (1u128 << m.to) != 0;
        // 合駒は「無駄合い（基準 v2）なら応手に数えない」か「実際に指した局面が r-1 手以内に詰む」の
        // どちらかで片付く。無駄合いの判定（取った駒を玉方に返した局面が r 手以内に詰むか）を先にし、
        // 探索の記録で実際の局面が詰むと分かっている合駒だけ実際の局面を先に調べる
        // （片付かない側を先に調べると、詰まないことの確認に大きな木が要るため）。
        let child_first = interpose && r >= 1 && {
            let u = pos.do_move(ctx, m);
            let search = !self.lower && r - 1 >= CERT_MIN_PLIES;
            let p = self.hints.as_mut().map_or(false, |h| h.proven(pos, r - 1, search));
            pos.undo_move(m, u);
            p
        };
        // 無駄合いでないと分かった判定が千日手に依存したなら、逃れもそれに依存する
        let mut udep = NODEP;
        if interpose && !child_first {
            match self.useless(pos, m, r)? {
                (true, _) => return Some((true, NODEP)),
                (false, ud) => udep = ud,
            }
        }
        // 実際に指した局面が r-1 手以内に詰むか（残り0手なら調べられないので詰まない扱い）
        let d = if r == 0 {
            NODEP
        } else {
            let u = pos.do_move(ctx, m);
            let v = match self.path_index(pos.key) {
                // 手順上の局面へ戻る：この経路では詰まない（千日手）
                Some(i) => Some((false, i)),
                None => self.attack(pos, r - 1),
            };
            pos.undo_move(m, u);
            match v? {
                (true, _) => return Some((true, NODEP)),
                (false, d) => d,
            }
        };
        if interpose && child_first {
            match self.useless(pos, m, r)? {
                (true, _) => return Some((true, NODEP)),
                (false, ud) => udep = ud,
            }
        }
        Some((false, d.min(udep)))
    }

    /// 下限の検査の玉方の局面：逃れの応手を、局面数の枠を広げながら順に試す。
    /// ヒントの逃れが外れて大きな木に入り込んでも、他の応手で早く逃れられればそちらを使う。
    /// 枠で打ち切った応手は、全ての応手を一巡した後に枠を広げて調べ直す（調べ終えた部分は記録で再利用される）。
    fn defend_rounds(&mut self, pos: &mut Position, moves: Vec<Move>, r: u32, block: u128) -> Res {
        let outer = self.local_limit;
        let mut pending = moves;
        let mut budget = round_base();
        loop {
            let mut next = Vec::new();
            for m in pending {
                self.local_limit = outer.min(self.nodes.saturating_add(budget));
                let v = self.reply(pos, m, r, block);
                self.local_limit = outer;
                match v {
                    Some((true, _)) => {}
                    Some((false, d)) => return Some((false, d)),
                    None => {
                        if self.aborted.is_some() || self.nodes > outer {
                            return None; // 全体の上限、または外側の枠で打ち切り
                        }
                        next.push(m);
                    }
                }
            }
            if next.is_empty() {
                return Some((true, NODEP));
            }
            pending = next;
            budget = budget.saturating_mul(4);
        }
    }

    /// 玉方の手番の局面 pos（残り r 手）で、持駒を打つ合駒 m が無駄合いか（基準 v2）。
    /// Some(true) 無駄合い、Some(false) 無駄合いでない、None 打ち切り。
    fn useless(&mut self, pos: &mut Position, m: Move, r: u32) -> Option<(bool, usize)> {
        let ctx = self.ctx;
        let king = pos.king_sq(ctx, Side::Defender)?;
        let u = pos.do_move(ctx, m);
        let mut out = Some((false, NODEP));
        for c in beyond_captures(ctx, pos, king, m.to, self.rule == MudaaiRule::ExcludeAny) {
            let uc = pos.do_move(ctx, c);
            pos.transfer_hand_one(ctx, Side::Attacker, Side::Defender, m.kind);
            let v = match self.path_index(pos.key) {
                Some(i) => Some((false, i)), // 手順上の局面：この経路では詰まない（千日手）
                None => self.defend(pos, r),
            };
            pos.transfer_hand_one(ctx, Side::Defender, Side::Attacker, m.kind);
            pos.undo_move(c, uc);
            match v {
                None => {
                    out = None;
                    break;
                }
                Some((true, _)) => {
                    out = Some((true, NODEP));
                    break;
                }
                Some((false, d)) => {
                    if let Some((false, od)) = out {
                        out = Some((false, od.min(d)));
                    }
                }
            }
        }
        pos.undo_move(m, u);
        out
    }
}

/// 合駒（マス s）の直後の局面で、玉 king から見て s の向こう側（同じ向きの一直線上）にある
/// 攻め方の駒が s の合駒を取る王手（成・不成とも）。any（基準 v3）なら向こう側に限らず全ての駒の取り。
fn beyond_captures(ctx: &Ctx, pos: &mut Position, king: Square, s: Square, any: bool) -> Vec<Move> {
    let (kf, kr) = (sq_file(king) as i32, sq_rank(king) as i32);
    let (mf, mr) = (sq_file(s) as i32, sq_rank(s) as i32);
    let (d1f, d1r) = (mf - kf, mr - kr);
    pos.tsume_moves(ctx)
        .into_iter()
        .filter(|c| {
            c.to == s
                && c.from.map_or(false, |from| {
                    if any {
                        return true;
                    }
                    let (d2f, d2r) = (sq_file(from) as i32 - mf, sq_rank(from) as i32 - mr);
                    d1f * d2r == d1r * d2f && d1f.signum() == d2f.signum() && d1r.signum() == d2r.signum()
                })
        })
        .collect()
}

impl<'a, 'h> Checker<'a, 'h> {
    fn new(ctx: &'a Ctx, rule: MudaaiRule, hints: Option<&'h mut dyn Hints>, max_nodes: u64, max_seconds: Option<f64>) -> Self {
        Checker {
            ctx,
            rule,
            hints,
            lower: false,
            certs: 0,
            memo: HashMap::new(),
            path: Vec::new(),
            path_set: HashSet::new(),
            nodes: 0,
            max_nodes,
            max_seconds,
            stop: None,
            dbg_skip: 0,
            local_limit: u64::MAX,
            clock: Clock::start(),
            aborted: None,
        }
    }
}

/// 個々の判定（r 手以内に詰むか、合駒が無駄合いか）の確認結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryOutcome {
    /// 独立した検査でも同じ結論
    Agree,
    /// 独立した検査では逆の結論
    Disagree,
    /// 上限（局面数・時間）に達して確かめられなかった（理由）
    Aborted(String),
}

/// 探索の個々の判定を、独立した検査で確かめる（作品検証の結果の検査に使う）。
/// 確かめた結論の記録は判定の間で共有する。判定はどれも手順上の局面のない状態から行う。
pub struct QueryChecker<'a, 'h> {
    ch: Checker<'a, 'h>,
}

impl<'a, 'h> QueryChecker<'a, 'h> {
    pub fn new(ctx: &'a Ctx, rule: MudaaiRule, hints: Option<&'h mut dyn Hints>, max_seconds: Option<f64>) -> Self {
        QueryChecker { ch: Checker::new(ctx, rule, hints, u64::MAX, max_seconds) }
    }

    fn outcome(&mut self, v: Option<bool>, expected: bool) -> QueryOutcome {
        match v {
            Some(b) if b == expected => QueryOutcome::Agree,
            Some(_) => QueryOutcome::Disagree,
            None => QueryOutcome::Aborted(self.ch.aborted.clone().unwrap_or_default()),
        }
    }

    /// 局面（手番に応じて攻め方／玉方）が r 手以内に詰むか（expected）を確かめる。
    pub fn confirm_mates(&mut self, pos: &Position, r: u32, expected: bool) -> QueryOutcome {
        // 詰まないことを確かめるときは逃れの応手の証明書、詰むことなら詰む王手の証明書を使う
        self.ch.lower = !expected;
        let v = self.ch.mates(&mut pos.clone(), r).map(|x| x.0);
        self.outcome(v, expected)
    }

    /// 玉方の手番の局面 pos（残り r 手）で、合駒 m が無駄合い（基準 v2）か（expected）を確かめる。
    pub fn confirm_useless(&mut self, pos: &Position, m: Move, r: u32, expected: bool) -> QueryOutcome {
        self.ch.lower = !expected;
        let v = self.ch.useless(&mut pos.clone(), m, r).map(|x| x.0);
        self.outcome(v, expected)
    }

    /// 調べた局面の数
    pub fn nodes(&self) -> u64 {
        self.ch.nodes
    }
}

/// 初形 root の最短手数が total 手（攻め方最短・玉方最長）であることを独立に検査する。
pub fn check_length(
    ctx: &Ctx,
    root: &Position,
    rule: MudaaiRule,
    total: u32,
    hints: Option<&mut dyn Hints>,
    max_nodes: u64,
    max_seconds: Option<f64>,
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> CheckOutcome {
    let mut ch = Checker::new(ctx, rule, hints, max_nodes, max_seconds);
    ch.stop = stop;
    let mut pos = root.clone();
    // 上限：total 手以内に詰む
    match ch.mates(&mut pos, total) {
        None => return CheckOutcome::Incomplete(ch.aborted.unwrap_or_default()),
        Some((false, _)) => return CheckOutcome::Failed(format!("{total}手以内の詰みを確認できない")),
        Some((true, _)) => {}
    }
    if std::env::var_os("TSUME_DEBUG").is_some() {
        eprintln!("[検査] 上限（{total}手以内に詰む）を確認：{} 局面、{:.1} 秒", ch.nodes, ch.clock.elapsed_seconds());
    }
    // 下限：total-2 手以内には詰まない
    if total >= 2 {
        ch.lower = true;
        match ch.mates(&mut pos, total - 2) {
            None => return CheckOutcome::Incomplete(ch.aborted.unwrap_or_default()),
            Some((true, _)) => return CheckOutcome::Failed(format!("{}手以内に詰む", total - 2)),
            Some((false, _)) => {}
        }
    }
    if std::env::var_os("TSUME_DEBUG").is_some() {
        eprintln!("[検査] 下限を確認：{} 局面、証明書 {} 件、{:.1} 秒", ch.nodes, ch.certs, ch.clock.elapsed_seconds());
    }
    CheckOutcome::Verified(ch.nodes)
}
