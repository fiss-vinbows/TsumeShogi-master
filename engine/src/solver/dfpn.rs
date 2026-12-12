//! df-pn 探索（段階4の改良版）。
//!
//! 証明数 pn・反証数 dn は「攻め方が詰ませること」に対する値。
//! 攻め方の手番（OR節点）では pn=子の最小、dn=子の和。
//! 玉方の手番（AND節点）では pn=子の和、dn=子の最小。
//!
//! 改良点
//! 1. 持ち駒の優越関係：局面表は盤面（と手番）で引き、攻め方の持ち駒を比べる。
//!    盤面が同じなら、攻め方の持ち駒が多い（玉方の持ち駒が少ない）ほど攻め方に有利。
//!    持ち駒は打たなくてもよく、玉方の合駒の選択肢は減るだけなので、この関係は
//!    特殊駒を含む任意の駒定義で成り立つ（仕様 13.3 の「成立を確認できた場合だけ使う」）。
//!    - 少ない持ち駒で詰みが証明済み → 多い持ち駒でも詰み
//!    - 多い持ち駒で不詰が確定済み   → 少ない持ち駒でも不詰
//! 2. 循環に依存した不詰の管理：同一局面に戻る子は「詰まない」とみなすが、
//!    その不詰は「どの祖先局面に戻ったか」（依存先）を記録し、依存先がすべて現在の
//!    手順上にある場合だけ再利用する。依存先が自分自身だけになれば確定した不詰になる
//!    （仕様 第9節：履歴依存の結果を別の探索経路へ誤って流用しない）。
//! 3. 1+ε 法：子の閾値を 2番目の値の (1+ε) 倍にして、兄弟間の行き来を減らす。
//! 4. 局面表の整理：上限に達したら、探索量の少ない未確定の記録から消す。
//!    証明済み・確定した不詰の記録は証明の取り出しに必要なため残す。

use crate::fasthash::FastSet as HashSet;
use std::sync::atomic::Ordering;

use super::{Limits, Progress, Status, StopReason};
use crate::piece::Side;
use crate::position::{Ctx, Position};
use super::tt::{HandCodec, Table, PN_INF};

pub const INF: u64 = 1 << 50;
/// 深さ上限による打ち切りを表す依存先（手順上に現れることのない値）。
const DEPTH_CUT: u64 = 0;
/// 依存先の記録数の上限。超えたら DEPTH_CUT 扱い（再利用しない）にする。
const MAX_TARGETS: usize = 8;

/// 子局面の値。
#[derive(Clone, Debug)]
struct Val {
    pn: u64,
    dn: u64,
    targets: Vec<u64>,
    /// 詰みの場合の証明駒（詰みに最低限必要な攻め方の持ち駒）。
    ph: Option<Vec<u8>>,
}

impl Val {
    fn unknown() -> Val {
        Val { pn: 1, dn: 1, targets: Vec::new(), ph: None }
    }
    fn disproof(targets: Vec<u64>) -> Val {
        Val { pn: INF, dn: 0, targets, ph: None }
    }
    fn proof(ph: Vec<u8>) -> Val {
        Val { pn: 0, dn: INF, targets: Vec::new(), ph: Some(ph) }
    }
}

use crate::clock::Clock;

#[inline]
fn short(k: u128) -> u64 {
    let s = (k as u64) ^ ((k >> 64) as u64);
    if s == DEPTH_CUT { 1 } else { s }
}

/// 探索内部の値（u64）を局面表の u32 に直す。∞ は PN_INF、それ以外は PN_INF 未満に丸める。
#[inline]
fn to32(x: u64) -> u32 {
    if x >= INF { PN_INF } else { x.min(PN_INF as u64 - 1) as u32 }
}
#[inline]
fn from32(x: u32) -> u64 {
    if x == PN_INF { INF } else { x as u64 }
}

pub struct Dfpn<'a> {
    ctx: &'a Ctx,
    limits: Limits,
    tt: Table,
    codec: Option<HandCodec>,
    path: HashSet<u64>,
    pub nodes: u64,
    aborted: Option<StopReason>,
    start: Clock,
    /// 1+ε 法の ε（0 なら通常の df-pn）。
    epsilon: f64,
    max_depth_seen: u32,
    root_val: (u64, u64),
    next_progress: u64,
    gc_count: u32,
}

impl<'a> Dfpn<'a> {
    pub fn new(ctx: &'a Ctx, limits: Limits) -> Self {
        let epsilon = limits.epsilon;
        let tt = Table::new(limits.max_memory_mib.map(|m| m * 1024 * 1024));
        Dfpn {
            ctx,
            limits,
            tt,
            codec: HandCodec::new(&ctx.inventory),
            path: HashSet::default(),
            nodes: 0,
            aborted: None,
            start: Clock::start(),
            epsilon,
            max_depth_seen: 0,
            root_val: (1, 1),
            next_progress: PROGRESS_INTERVAL,
            gc_count: 0,
        }
    }

    pub fn elapsed(&self) -> f64 {
        self.start.elapsed_seconds()
    }

    pub fn tt_len(&self) -> usize {
        self.tt.len()
    }

    #[inline]
    fn bkey(pos: &Position) -> u64 {
        short(pos.board_key())
    }

    #[inline]
    fn codec(&self) -> &HandCodec {
        self.codec.as_ref().expect("持ち駒の符号化に未対応")
    }

    #[inline]
    fn hand_of(&self, pos: &Position) -> u128 {
        self.codec().pack(&pos.hands[Side::Attacker.idx()])
    }

    /// 持ち駒の優越関係を使って、詰みが証明済みか。
    pub fn is_proven(&self, pos: &Position) -> bool {
        let h = self.hand_of(pos);
        let c = self.codec();
        let mut found = false;
        self.tt.for_each(Self::bkey(pos), |s| {
            found = s.pn == 0 && c.le(s.hand(), h);
            !found
        });
        found
    }

    /// 局面を追加で探索して詰みを証明してみる（証明の取り出しで、成る手の候補を加えるため）。
    /// budget は追加で探索する局面数の上限。結果は局面表に記録され、最後に独立した検査を通る。
    pub fn try_prove(&mut self, pos: &mut Position, budget: u64) -> bool {
        if self.is_proven(pos) {
            return true;
        }
        let saved_limit = self.limits.max_nodes;
        let saved_abort = self.aborted.take();
        self.limits.max_nodes = Some(self.nodes + budget);
        self.path.clear();
        self.mid(pos, INF, INF, 0);
        self.path.clear();
        self.limits.max_nodes = saved_limit;
        self.aborted = saved_abort;
        self.is_proven(pos)
    }

    /// 不詰の証拠を集める途中で、玉方の局面の応手に不詰の記録が見つからないときの再探索。
    /// path は根からその局面の手前までの局面（これらへ戻る応手は、その経路での不詰として扱う）。
    /// 循環に依存した不詰が確定したとき、根拠になった子の暫定の記録は、別の経路での探索で
    /// 上書きされたり整理で消えたりする。その応手の記録を同じ経路の上で作り直す。
    /// 結果は手掛かりで、正しさは検査器（不動点計算）が判定する。
    pub fn try_disprove(&mut self, pos: &mut Position, path: &[u128], budget: u64) {
        let saved_limit = self.limits.max_nodes;
        let saved_abort = self.aborted.take();
        self.limits.max_nodes = Some(self.nodes + budget);
        self.path.clear();
        for &k in path {
            self.path.insert(short(k));
        }
        self.mid(pos, INF, INF, 0);
        self.path.clear();
        self.limits.max_nodes = saved_limit;
        self.aborted = saved_abort;
    }

    /// 詰みを証明した王手（記録があれば）。証明の取り出しで最初にたどる。
    pub fn proven_move(&self, pos: &Position) -> Option<crate::position::Move> {
        let h = self.hand_of(pos);
        let c = self.codec();
        let mut found = None;
        self.tt.for_each(Self::bkey(pos), |s| {
            if s.pn == 0 && c.le(s.hand(), h) {
                found = s.best_move().map(decode_move);
            }
            found.is_none()
        });
        found
    }

    /// 不詰（暫定を含む）とされているか。不詰の証拠を集める際の手掛かりとして使う。
    pub fn is_disproven(&self, pos: &Position) -> bool {
        let h = self.hand_of(pos);
        let c = self.codec();
        let mut found = false;
        self.tt.for_each(Self::bkey(pos), |s| {
            found = s.dn == 0 && c.le(h, s.hand());
            !found
        });
        found
    }

    pub fn search(&mut self, pos: &mut Position) -> Status {
        if self.codec.is_none() {
            return Status::Unknown(StopReason::Unsupported(
                "持ち駒の種類・枚数が多すぎて局面表に記録できません".into(),
            ));
        }
        let r = self.mid(pos, INF, INF, 0);
        if r.pn == 0 {
            return Status::Mate;
        }
        if let Some(a) = self.aborted.clone() {
            return Status::Unknown(a);
        }
        if r.dn == 0 {
            // 暫定の不詰を含む場合もここでは候補として返し、solve() で不詰の証拠を検査する。
            return Status::NoMate;
        }
        Status::Unknown(StopReason::Inconclusive)
    }

    fn check_limits(&mut self) -> bool {
        if self.aborted.is_some() {
            return true;
        }
        if let Some(m) = self.limits.max_nodes {
            if self.nodes >= m {
                self.aborted = Some(StopReason::NodeLimit);
            }
        }
        if self.tt.needs_gc() {
            self.gc_count += 1;
            if !self.tt.gc(0.5) {
                self.aborted = Some(StopReason::MemoryLimit);
            }
        }
        if self.nodes % 1024 == 0 {
            if let Some(s) = &self.limits.stop {
                if s.load(Ordering::Relaxed) {
                    self.aborted = Some(StopReason::Stopped);
                }
            }
            if let Some(t) = self.limits.max_seconds {
                if self.elapsed() >= t {
                    self.aborted = Some(StopReason::TimeLimit);
                }
            }
        }
        if self.nodes >= self.next_progress {
            self.next_progress += PROGRESS_INTERVAL;
            if let Some(cb) = &self.limits.progress {
                cb(&Progress {
                    nodes: self.nodes,
                    elapsed_seconds: self.elapsed(),
                    tt_entries: self.tt.len(),
                    max_depth: self.max_depth_seen,
                    root_pn: self.root_val.0,
                    root_dn: self.root_val.1,
                    gc_count: self.gc_count,
                });
            }
        }
        self.aborted.is_some()
    }

    fn lookup(&self, pos: &Position) -> Val {
        let full = short(pos.key);
        if self.path.contains(&full) {
            // 同一局面に戻った：この経路では詰まない。依存先はその局面。
            return Val::disproof(vec![full]);
        }
        let h = self.hand_of(pos);
        let c = self.codec();
        let bk = Self::bkey(pos);
        let mut res: Option<Val> = None;
        let mut exact: Option<super::tt::Slot> = None;
        self.tt.for_each(bk, |s| {
            if s.pn == 0 && c.le(s.hand(), h) {
                res = Some(Val::proof(c.unpack(s.hand())));
                return false;
            }
            if s.dn == 0 && !s.is_tentative() && c.le(h, s.hand()) {
                res = Some(Val::disproof(Vec::new()));
                return false;
            }
            if s.hand() == h {
                exact = Some(*s);
            }
            true
        });
        if let Some(r) = res {
            return r;
        }
        match exact {
            Some(s) if s.dn == 0 => {
                // 暫定の不詰：依存先がすべて現在の手順上にあれば有効
                match self.tt.targets_of(bk, h) {
                    Some(t) if t.iter().all(|x| self.path.contains(x)) => Val::disproof(t.to_vec()),
                    _ => Val::unknown(),
                }
            }
            Some(s) => Val { pn: from32(s.pn), dn: from32(s.dn), targets: Vec::new(), ph: None },
            None => Val::unknown(),
        }
    }

    fn store(&mut self, pos: &Position, v: &Val, work: u64) {
        self.store_with_move(pos, v, work, None);
    }

    fn store_with_move(&mut self, pos: &Position, v: &Val, work: u64, best: Option<crate::position::Move>) {
        // 詰みは証明駒（最低限必要な持ち駒）で記録し、優越関係で広く再利用する。
        let hand = match &v.ph {
            Some(ph) if v.pn == 0 => self.codec().pack(ph),
            _ => self.hand_of(pos),
        };
        let targets = if v.dn == 0 && !v.targets.is_empty() { Some(&v.targets[..]) } else { None };
        let ok = self.tt.store(
            Self::bkey(pos),
            hand,
            to32(v.pn),
            to32(v.dn),
            work.min(u32::MAX as u64) as u32,
            targets,
            match best {
                Some(m) if v.pn == 0 => encode_move(m) + 1,
                _ => 0,
            },
        );
        if !ok {
            // 整理しても記録できない：メモリ上限
            self.gc_count += 1;
            if !self.tt.gc(0.5) {
                self.aborted = Some(StopReason::MemoryLimit);
            }
        }
    }

    fn mid(&mut self, pos: &mut Position, th_pn: u64, th_dn: u64, depth: u32) -> Val {
        self.nodes += 1;
        self.max_depth_seen = self.max_depth_seen.max(depth);
        let start_nodes = self.nodes;
        if depth > 0 {
            let v = self.lookup(pos);
            if v.pn == 0 || v.dn == 0 {
                return v;
            }
        }
        if self.check_limits() {
            return self.lookup(pos);
        }
        let ctx = self.ctx;
        let or_node = pos.side_to_move == Side::Attacker;
        #[cfg(feature = "search-profile")]
        let t0 = prof_now();
        let moves = pos.tsume_moves(ctx);
        #[cfg(feature = "search-profile")]
        {
            PROF_GEN.fetch_add(prof_since(t0), std::sync::atomic::Ordering::Relaxed);
            if or_node { PROF_OR.fetch_add(1, std::sync::atomic::Ordering::Relaxed); } else { PROF_AND.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
            PROF_CHILD.fetch_add(moves.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        if moves.is_empty() {
            // 攻め方に王手がなければ不詰、玉方に応手がなければ詰み。
            let v = if or_node {
                Val::disproof(Vec::new())
            } else {
                Val::proof(self.and_proof_hand(pos, None))
            };
            self.store(pos, &v, 1);
            return v;
        }
        if depth >= self.limits.max_depth {
            let v = Val::disproof(vec![DEPTH_CUT]);
            self.store(pos, &v, 1);
            return v;
        }

        let me = short(pos.key);
        // 子局面の値を最初に一度だけ引き、以後は探索した子だけ更新する。
        #[cfg(feature = "search-profile")]
        let t1 = prof_now();
        let mut cv: Vec<(crate::position::Move, Val)> = moves
            .into_iter()
            .map(|m| {
                let u = pos.do_move(ctx, m);
                let v = self.lookup(pos);
                pos.undo_move(m, u);
                (m, v)
            })
            .collect();

        #[cfg(feature = "search-profile")]
        PROF_INIT.fetch_add(prof_since(t1), std::sync::atomic::Ordering::Relaxed);
        // 合駒の即時証明：玉方の手番で、まだ調べていない合駒の応手について、遠くから王手していた
        // 駒でその合駒を取った局面が局面表で詰みと分かっていれば、合駒の局面を証明済みにする
        // （別の駒での合駒の証明が、持ち駒の優越関係でそのまま使えることが多い）。
        if !or_node {
            let block = pos.check_block_mask(ctx);
            if block != 0 {
                for i in 0..cv.len() {
                    let (m, ref v) = cv[i];
                    if m.from.is_some() || block & (1u128 << m.to) == 0 || v.pn == 0 || v.dn == 0 {
                        continue;
                    }
                    if let Some(proved) = self.quick_interpose_proof(pos, m) {
                        cv[i].1 = proved;
                    }
                }
            }
        }

        self.path.insert(me);
        let result;
        let mut proof_move = None;
        loop {
            let (mut pn, mut dn) = if or_node { (INF, 0u64) } else { (0u64, INF) };
            let mut best = 0usize;
            let mut second = INF;
            for (i, (_, v)) in cv.iter().enumerate() {
                if or_node {
                    dn = (dn + v.dn).min(INF);
                    if v.pn < pn {
                        second = pn;
                        pn = v.pn;
                        best = i;
                    } else if v.pn < second {
                        second = v.pn;
                    }
                } else {
                    pn = (pn + v.pn).min(INF);
                    if v.dn < dn {
                        second = dn;
                        dn = v.dn;
                        best = i;
                    } else if v.dn < second {
                        second = v.dn;
                    }
                }
            }
            if depth == 0 {
                self.root_val = (pn, dn);
            }
            if pn == 0 || dn == 0 || pn >= th_pn || dn >= th_dn || self.aborted.is_some() {
                let targets = if dn == 0 { self.disproof_targets(&cv, or_node, me) } else { Vec::new() };
                let ph = if pn == 0 {
                    Some(if or_node {
                        self.or_proof_hand(pos, cv[best].0, cv[best].1.ph.as_deref())
                    } else {
                        let mut acc = vec![0u8; ctx.kind_count()];
                        for (_, v) in &cv {
                            if let Some(p) = &v.ph {
                                for (a, &x) in acc.iter_mut().zip(p) {
                                    *a = (*a).max(x);
                                }
                            }
                        }
                        self.and_proof_hand(pos, Some(acc))
                    })
                } else {
                    None
                };
                if or_node && pn == 0 {
                    proof_move = Some(cv[best].0);
                }
                result = Val { pn, dn, targets, ph };
                break;
            }
            let grow = |x: u64| -> u64 {
                if x >= INF {
                    INF
                } else {
                    let e = (x as f64 * (1.0 + self.epsilon)).ceil() as u64;
                    e.max(x + 1).min(INF)
                }
            };
            let (best_pn, best_dn) = (cv[best].1.pn, cv[best].1.dn);
            let (c_th_pn, c_th_dn) = if or_node {
                (th_pn.min(grow(second)), (th_dn - dn).saturating_add(best_dn).min(INF))
            } else {
                ((th_pn - pn).saturating_add(best_pn).min(INF), th_dn.min(grow(second)))
            };
            let m = cv[best].0;
            let u = pos.do_move(ctx, m);
            let v = self.mid(pos, c_th_pn, c_th_dn, depth + 1);
            pos.undo_move(m, u);
            cv[best].1 = v;
        }
        self.path.remove(&me);
        self.store_with_move(pos, &result, self.nodes - start_nodes + 1, proof_move);
        result
    }

    /// 攻め方の手番で、子の証明駒から自分の証明駒を求める。
    /// 駒打ちならその駒を1枚加え、駒取りなら取った駒を1枚減らす。実際の持ち駒を上限とする。
    /// 合駒 m（玉方の手番の局面 pos で打つ）の後、遠くから王手していた駒で取った局面が証明済みなら、
    /// 合駒の局面（攻め方の手番）を証明済みとして記録し、その値を返す。
    fn quick_interpose_proof(&mut self, pos: &mut Position, m: crate::position::Move) -> Option<Val> {
        let ctx = self.ctx;
        let u = pos.do_move(ctx, m);
        let mut found: Option<(crate::position::Move, Vec<u8>)> = None;
        if let Some(from) = pos.first_piece_beyond(ctx, m.to) {
            if matches!(pos.board[from as usize], Some(p) if p.side == Side::Attacker) {
                for c in pos.moves_from(ctx, from).into_iter().filter(|c| c.to == m.to) {
                    let u2 = pos.do_move(ctx, c);
                    // 合法（自玉が安全）で王手になっている取りだけ
                    let legal = !pos.in_check(ctx, Side::Attacker) && pos.in_check(ctx, Side::Defender);
                    let v = if legal { Some(self.lookup(pos)) } else { None };
                    pos.undo_move(c, u2);
                    if let Some(v) = v {
                        if v.pn == 0 {
                            found = Some((c, v.ph.unwrap_or_else(|| pos.hands[Side::Attacker.idx()].clone())));
                            break;
                        }
                    }
                }
            }
        }
        let result = found.map(|(c, child_ph)| {
            let ph = self.or_proof_hand(pos, c, Some(&child_ph));
            let v = Val::proof(ph);
            self.store_with_move(pos, &v, 1, Some(c));
            v
        });
        pos.undo_move(m, u);
        result
    }

    fn or_proof_hand(&self, pos: &Position, m: crate::position::Move, child: Option<&[u8]>) -> Vec<u8> {
        let hand = &pos.hands[Side::Attacker.idx()];
        let mut ph = match child {
            Some(c) => c.to_vec(),
            None => return hand.clone(), // 念のため：実際の持ち駒をそのまま使う
        };
        match m.from {
            None => ph[m.kind as usize] += 1,
            Some(_) => {
                if let Some(c) = pos.board[m.to as usize] {
                    ph[c.kind as usize] = ph[c.kind as usize].saturating_sub(1);
                }
            }
        }
        for (p, &h) in ph.iter_mut().zip(hand) {
            *p = (*p).min(h);
        }
        ph
    }

    /// 玉方の手番で、子の証明駒の和（各種類の最大）から自分の証明駒を求める。
    /// 合駒が可能な王手で、玉方が持っていない種類の駒は、攻め方の持ち駒がそれより少ないと
    /// 玉方が合駒に使えてしまうため、攻め方の持ち駒の全数を必要とする。
    fn and_proof_hand(&self, pos: &Position, acc: Option<Vec<u8>>) -> Vec<u8> {
        let ctx = self.ctx;
        let nk = ctx.kind_count();
        let hand = &pos.hands[Side::Attacker.idx()];
        let mut ph = acc.unwrap_or_else(|| vec![0u8; nk]);
        if pos.check_block_mask(ctx) != 0 {
            let dh = &pos.hands[Side::Defender.idx()];
            for k in 0..nk {
                if ctx.kinds[k].can_drop && dh[k] == 0 {
                    ph[k] = hand[k];
                }
            }
        }
        for (p, &h) in ph.iter_mut().zip(hand) {
            *p = (*p).min(h);
        }
        ph
    }

    /// 不詰になった節点の依存先を求める（自分自身への依存は解消する）。
    fn disproof_targets(&self, cv: &[(crate::position::Move, Val)], or_node: bool, me: u64) -> Vec<u64> {
        let mut t: Vec<u64> = if or_node {
            let mut all = Vec::new();
            for (_, v) in cv {
                for &x in &v.targets {
                    if !all.contains(&x) {
                        all.push(x);
                    }
                }
            }
            all
        } else {
            // 依存先の最も少ない反証の子を採用する
            cv.iter()
                .filter(|(_, v)| v.dn == 0)
                .min_by_key(|(_, v)| v.targets.len())
                .map(|(_, v)| v.targets.clone())
                .unwrap_or_default()
        };
        t.retain(|&x| x != me);
        if t.contains(&DEPTH_CUT) || t.len() > MAX_TARGETS {
            t = vec![DEPTH_CUT];
        }
        t
    }
}

/// 進行状況を通知する間隔（探索局面数）。
const PROGRESS_INTERVAL: u64 = 1 << 20;

/// 指し手を局面表の記録用の値（21ビット）に符号化する。
fn encode_move(m: crate::position::Move) -> u32 {
    let from = m.from.map_or(127u32, |f| f as u32);
    from | (m.to as u32) << 7 | (m.kind as u32) << 14 | (m.promote as u32) << 20
}

fn decode_move(v: u32) -> crate::position::Move {
    let from = v & 127;
    crate::position::Move {
        from: if from == 127 { None } else { Some(from as u8) },
        to: ((v >> 7) & 127) as u8,
        kind: ((v >> 14) & 63) as u8,
        promote: (v >> 20) & 1 == 1,
    }
}

// ---- 調査用の計測（search-profile 機能を有効にしたビルドだけ。TSUME_PROFILE=1 で表示） ----
#[cfg(feature = "search-profile")]
pub static PROF_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "search-profile")]
pub static PROF_INIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "search-profile")]
pub static PROF_OR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "search-profile")]
pub static PROF_AND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "search-profile")]
pub static PROF_CHILD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// 計測用の時計（WebAssembly では標準の時計が使えないため計測しない）
#[cfg(not(target_arch = "wasm32"))]
#[cfg(feature = "search-profile")]
type ProfInstant = std::time::Instant;
#[cfg(target_arch = "wasm32")]
#[cfg(feature = "search-profile")]
type ProfInstant = ();
#[cfg(not(target_arch = "wasm32"))]
#[cfg(feature = "search-profile")]
#[inline]
fn prof_now() -> ProfInstant {
    std::time::Instant::now()
}
#[cfg(target_arch = "wasm32")]
#[cfg(feature = "search-profile")]
#[inline]
fn prof_now() -> ProfInstant {}
#[cfg(not(target_arch = "wasm32"))]
#[cfg(feature = "search-profile")]
#[inline]
fn prof_since(t: ProfInstant) -> u64 {
    t.elapsed().as_nanos() as u64
}
#[cfg(target_arch = "wasm32")]
#[cfg(feature = "search-profile")]
#[inline]
fn prof_since(_t: ProfInstant) -> u64 {
    0
}
