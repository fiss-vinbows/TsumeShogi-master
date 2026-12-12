//! 証明木（詰みの証明）の抽出と、独立した再検査。
//!
//! 探索の局面表から「攻め方の手番では詰む一手、玉方の手番では全応手」をたどる
//! 有向非巡回グラフ（同一局面を共有する証明木）を作る。
//! 検査では合法手を改めて生成し、玉方のすべての応手が詰むこと、
//! 証明中に循環がないこと、終端が本当に詰みであることを確かめる。

use std::collections::{HashMap, HashSet};

use crate::piece::Side;
use crate::position::{Ctx, Key, Move, Position};

#[derive(Clone, Debug)]
pub struct ProofDag {
    /// 攻め方の手番の局面 → 選んだ王手。
    pub or_choice: HashMap<Key, Move>,
    /// 各局面からの詰みまでの手数（証明内での攻め方最短・玉方最長）。
    pub len: HashMap<Key, u32>,
}

/// 証明を抽出する。is_proven は局面表で「詰み証明済み」か（持ち駒の優越関係を含む）を返す。
///
/// 1. 深さ優先の取り出し（通常はこれで足りる。局面数が少ない）
///    手順上の局面へ戻る手は使わない。取り出せなかった局面は「失敗」として記憶して再試行を
///    避けるが、その失敗が手順上の局面（循環）や深さに依存した場合は記憶しない。
///    依存した失敗まで記憶すると、別の経路では取り出せる局面を取り出せなくなるため。
/// 2. 1で取り出せない場合は、証明済みの局面を集めて詰みまでの手数を不動点計算する方式
///    （extract_by_fixpoint）に切り替える。局面数が多くなりうるため上限を設ける。
pub fn extract(
    ctx: &Ctx,
    pos: &mut Position,
    is_proven: &dyn Fn(&Position) -> bool,
    proven_move: &dyn Fn(&Position) -> Option<Move>,
    try_prove: &dyn Fn(&Position) -> bool,
    max_depth: u32,
) -> Result<ProofDag, String> {
    let mut x = Extractor {
        ctx,
        is_proven,
        proven_move,
        try_prove,
        try_prove_calls: 0,
        max_depth,
        path: HashSet::new(),
        failed: HashSet::new(),
        visits: 0,
        dag: ProofDag {
            or_choice: HashMap::new(),
            len: HashMap::new(),
        },
    };
    let r = x.ext(pos, 0);
    if std::env::var_os("TSUME_DEBUG").is_some() {
        eprintln!("[調査] 取り出し：訪問 {}、成る手の追加証明 {} 回", x.visits, x.try_prove_calls);
    }
    if let (Some(_), _) = r {
        x.refine_main_line(pos);
        if std::env::var_os("TSUME_DEBUG").is_some() {
            eprintln!("[調査] 本手順の改善後：訪問 {}、追加証明 {} 回", x.visits, x.try_prove_calls);
        }
        return Ok(x.dag);
    }
    extract_by_fixpoint(ctx, pos, is_proven, max_depth)
}

/// 深さ優先の取り出しで訪れる局面数の上限（超えたら不動点計算の方式へ切り替える）。
const DFS_VISIT_LIMIT: u64 = 5_000_000;
/// 攻め方の手番で、証明が取れた後も他の証明済みの王手を比べて短い方を選ぶ局面数の目安。
/// これを超えたら、証明が取れた最初の手で打ち切る（証明済みの局面全体をたどらないため）。
const COMPARE_VISIT_LIMIT: u64 = 200_000;
/// 本手順の改善で、未証明の王手を追加で証明する回数の上限
/// （1回あたりの探索量は solver::TRY_PROVE_BUDGET）。
const TRY_PROVE_CALL_LIMIT: u32 = 60;

struct Extractor<'a> {
    ctx: &'a Ctx,
    is_proven: &'a dyn Fn(&Position) -> bool,
    /// 探索が詰みを証明したときの王手（局面表の記録）。最初にたどる。
    proven_move: &'a dyn Fn(&Position) -> Option<Move>,
    /// 未証明の局面を追加で探索して証明してみる。
    try_prove: &'a dyn Fn(&Position) -> bool,
    try_prove_calls: u32,
    max_depth: u32,
    path: HashSet<Key>,
    /// 経路に依存せずに取り出せなかった局面。
    failed: HashSet<Key>,
    visits: u64,
    dag: ProofDag,
}

impl Extractor<'_> {
    /// 返り値：(詰みまでの手数, 失敗が経路に依存したか)
    fn ext(&mut self, pos: &mut Position, depth: u32) -> (Option<u32>, bool) {
        let key = pos.key;
        if let Some(&l) = self.dag.len.get(&key) {
            return (Some(l), false);
        }
        if self.failed.contains(&key) {
            return (None, false);
        }
        self.visits += 1;
        if depth > self.max_depth || self.visits > DFS_VISIT_LIMIT {
            return (None, true);
        }
        let ctx = self.ctx;
        let mut moves = pos.tsume_moves(ctx);
        if pos.side_to_move == Side::Attacker {
            // 探索が詰みを証明した王手を先頭に並べる
            // 成る手を先に（同じ手数なら成を選ぶため）
            moves.sort_by_key(|m| !m.promote);
            if let Some(b) = (self.proven_move)(pos) {
                if let Some(i) = moves.iter().position(|&m| m == b) {
                    let m = moves.remove(i);
                    moves.insert(0, m);
                }
            }
        }
        self.path.insert(key);
        let mut dep = false;
        let result = if pos.side_to_move == Side::Attacker {
            let mut best: Option<(u32, Move)> = None;
            for m in moves {
                let u = pos.do_move(ctx, m);
                let ck = pos.key;
                if self.path.contains(&ck) {
                    dep = true;
                } else if (self.is_proven)(pos) {
                    match self.ext(pos, depth + 1) {
                        (Some(l), _) => {
                            // 手数が短い手を選ぶ。同じ手数なら成を優先する
                            let better = match best {
                                None => true,
                                Some((bl, bm)) => l < bl || (l == bl && m.promote && !bm.promote),
                            };
                            if better {
                                best = Some((l, m));
                            }
                        }
                        (None, d) => dep |= d,
                    }
                }
                pos.undo_move(m, u);
                if best.is_some() && self.visits > COMPARE_VISIT_LIMIT {
                    // 比べる上限を超えたら、証明が取れた手で打ち切る
                    // （全候補を調べ続けると証明済みの局面全体をたどってしまう）
                    break;
                }
            }
            best.map(|(l, m)| {
                self.dag.or_choice.insert(key, m);
                l + 1
            })
        } else if moves.is_empty() {
            Some(0)
        } else {
            let mut worst = Some(0u32);
            for m in moves {
                let u = pos.do_move(ctx, m);
                let r = if self.path.contains(&pos.key) {
                    (None, true)
                } else {
                    self.ext(pos, depth + 1)
                };
                pos.undo_move(m, u);
                match r {
                    (Some(l), _) => worst = worst.map(|w| w.max(l)),
                    (None, d) => {
                        dep |= d;
                        worst = None;
                        break;
                    }
                }
            }
            worst.map(|w| w + 1)
        };
        self.path.remove(&key);
        match result {
            Some(l) => {
                self.dag.len.insert(key, l);
                (Some(l), false)
            }
            None => {
                if !dep {
                    self.failed.insert(key);
                }
                (None, dep)
            }
        }
    }
}

impl Extractor<'_> {
    /// 本手順の改善：本手順上の攻め方の手番ごとに、他の王手も（必要なら追加の探索で）証明し、
    /// 詰みまでが短い手、同じ手数なら成る手に置き換える。置き換えると玉方の最長の応手も
    /// 変わりうるため、手数を計算し直して本手順をたどり直す。
    fn refine_main_line(&mut self, root: &Position) {
        let ctx = self.ctx;
        let mut refined: HashSet<Key> = HashSet::new();
        for _round in 0..REFINE_ROUNDS {
            if self.recompute_len(root).is_err() {
                return;
            }
            let mut changed = false;
            let mut pos = root.clone();
            let mut ancestors: Vec<Key> = Vec::new();
            loop {
                let key = pos.key;
                if pos.side_to_move == Side::Attacker {
                    let cur = match self.dag.or_choice.get(&key) {
                        Some(&m) => m,
                        None => break,
                    };
                    if refined.insert(key) {
                        if let Some(better) = self.better_choice(&mut pos, cur, &ancestors) {
                            let old = self.dag.or_choice.insert(key, better);
                            if self.recompute_len(root).is_err() {
                                // 置き換えで循環ができた：元に戻す
                                if let Some(o) = old {
                                    self.dag.or_choice.insert(key, o);
                                }
                                let _ = self.recompute_len(root);
                            } else {
                                changed = true;
                                break;
                            }
                        }
                    }
                    ancestors.push(key);
                    let m = self.dag.or_choice[&key];
                    pos.do_move(ctx, m);
                } else {
                    let mut best: Option<(u32, Move)> = None;
                    for m in pos.tsume_moves(ctx) {
                        let u = pos.do_move(ctx, m);
                        let l = self.dag.len.get(&pos.key).copied().unwrap_or(0);
                        pos.undo_move(m, u);
                        if best.map_or(true, |(bl, _)| l > bl) {
                            best = Some((l, m));
                        }
                    }
                    match best {
                        Some((_, m)) => {
                            ancestors.push(key);
                            pos.do_move(ctx, m);
                        }
                        None => break,
                    }
                }
            }
            if !changed {
                return;
            }
        }
    }

    /// 攻め方の手番で、今の手 cur より詰みまでが短い王手（同じなら成る手）があれば返す。
    fn better_choice(&mut self, pos: &mut Position, cur: Move, ancestors: &[Key]) -> Option<Move> {
        let ctx = self.ctx;
        let key = pos.key;
        let cur_len = {
            let u = pos.do_move(ctx, cur);
            let l = self.dag.len.get(&pos.key).copied();
            pos.undo_move(cur, u);
            l?
        };
        let mut moves = pos.tsume_moves(ctx);
        moves.sort_by_key(|m| !m.promote);
        let mut best: Option<(u32, Move)> = None;
        // 循環を避けるため、本手順上の祖先と自分自身を手順上の局面として扱う
        let saved_path = std::mem::take(&mut self.path);
        self.path.extend(ancestors.iter().copied());
        self.path.insert(key);
        for m in moves {
            if m == cur {
                continue;
            }
            let u = pos.do_move(ctx, m);
            let ck = pos.key;
            let mut proven = !self.path.contains(&ck) && (self.is_proven)(pos);
            // 追加の探索は「今の手が不成で、同じ手の成」だけに限る（成を選ぶため）。
            // 他の未証明の王手まで試すと時間がかかりすぎる（最短手順は「手数の検証」で確かめる）。
            let promote_of_cur = m.promote && !cur.promote && m.from == cur.from && m.to == cur.to && m.kind == cur.kind;
            if !proven && promote_of_cur && !self.path.contains(&ck) && self.try_prove_calls < TRY_PROVE_CALL_LIMIT {
                self.try_prove_calls += 1;
                proven = (self.try_prove)(pos);
            }
            if proven {
                if let (Some(l), _) = self.ext(pos, 0) {
                    let better = l < cur_len || (l == cur_len && m.promote && !cur.promote);
                    let better_than_best = match best {
                        None => true,
                        Some((bl, bm)) => l < bl || (l == bl && m.promote && !bm.promote),
                    };
                    if better && better_than_best {
                        best = Some((l, m));
                    }
                }
            }
            pos.undo_move(m, u);
        }
        self.path = saved_path;
        best.map(|(_, m)| m)
    }

    /// 取り出した証明（攻め方の選択は固定）について、各局面の詰みまでの手数を計算し直す。
    /// 攻め方＝選んだ手の先＋1、玉方＝全応手の最大＋1、詰み＝0。循環があれば Err。
    fn recompute_len(&mut self, root: &Position) -> Result<(), ()> {
        let ctx = self.ctx;
        let mut len: HashMap<Key, u32> = HashMap::new();
        let mut in_progress: HashSet<Key> = HashSet::new();
        // 明示的なスタックで後順に計算する（深い証明でも再帰しない）
        enum Step {
            Enter(Position),
            Exit(Position),
        }
        let mut stack = vec![Step::Enter(root.clone())];
        while let Some(step) = stack.pop() {
            match step {
                Step::Enter(mut p) => {
                    if len.contains_key(&p.key) {
                        continue;
                    }
                    if !in_progress.insert(p.key) {
                        return Err(()); // 循環
                    }
                    let children: Vec<Move> = if p.side_to_move == Side::Attacker {
                        vec![*self.dag.or_choice.get(&p.key).ok_or(())?]
                    } else {
                        p.tsume_moves(ctx)
                    };
                    stack.push(Step::Exit(p.clone()));
                    for m in children {
                        let u = p.do_move(ctx, m);
                        if in_progress.contains(&p.key) && !len.contains_key(&p.key) {
                            return Err(());
                        }
                        if !len.contains_key(&p.key) {
                            stack.push(Step::Enter(p.clone()));
                        }
                        p.undo_move(m, u);
                    }
                }
                Step::Exit(mut p) => {
                    let key = p.key;
                    let v = if p.side_to_move == Side::Attacker {
                        let m = self.dag.or_choice[&key];
                        let u = p.do_move(ctx, m);
                        let l = *len.get(&p.key).ok_or(())?;
                        p.undo_move(m, u);
                        l + 1
                    } else {
                        let mut mx: Option<u32> = None;
                        for m in p.tsume_moves(ctx) {
                            let u = p.do_move(ctx, m);
                            let l = len.get(&p.key).copied();
                            p.undo_move(m, u);
                            let l = l.ok_or(())?;
                            mx = Some(mx.map_or(l, |x| x.max(l)));
                        }
                        mx.map_or(0, |x| x + 1)
                    };
                    in_progress.remove(&key);
                    len.insert(key, v);
                }
            }
        }
        // 証明に使わなくなった局面の手数も残す（変化の表示で参照するため）が、新しい値で上書きする
        for (k, v) in len {
            self.dag.len.insert(k, v);
        }
        Ok(())
    }
}

/// 本手順の改善を繰り返す回数の上限。
const REFINE_ROUNDS: usize = 200;

/// 予備の取り出し方式（深さ優先で取り出せない場合に使う）。
///
/// 手順：
/// 1. 根から「攻め方の手番では証明済みの子、玉方の手番では全応手」をたどって局面を集める。
///    持ち駒の優越関係を使うと、証明済みの局面どうしが循環してつながることがある。
/// 2. 各局面の「詰みまでの手数」を繰り返し計算して確定させる（不動点計算）。
///    攻め方の手番＝子の最小＋1、玉方の手番＝子の最大＋1、詰みの局面＝0。循環だけで
///    支えられた局面は確定しない（∞のまま）。
/// 3. 攻め方の手番では手数が1減る子を選ぶ。手数が必ず減るので、取り出した証明に循環はない。
/// 以前の方式（深さ優先で手順上の局面を除外し、失敗を記憶する）は、経路に依存した失敗を
/// 別の経路で再利用してしまい、証明があるのに取り出せないことがあったため置き換えた。
fn extract_by_fixpoint(
    ctx: &Ctx,
    pos: &mut Position,
    is_proven: &dyn Fn(&Position) -> bool,
    max_depth: u32,
) -> Result<ProofDag, String> {
    // WebAssembly 版（使えるメモリが4GBまで）でも収まる上限
    const NODE_LIMIT: usize = 2_000_000;
    struct Node {
        key: Key,
        or_node: bool,
        /// (指し手, 子の番号)。攻め方の手番は証明済みの子だけ。
        children: Vec<(Move, usize)>,
        /// 玉方の手番で、証明されていない応手がある（この局面は詰みとして確定しない）。
        open: bool,
    }
    let mut index: HashMap<Key, usize> = HashMap::new();
    let mut nodes: Vec<Node> = Vec::new();
    // 1. 局面を集める（明示的なスタックで深い再帰を避ける）
    let mut stack: Vec<Position> = vec![pos.clone()];
    index.insert(pos.key, 0);
    nodes.push(Node { key: pos.key, or_node: pos.side_to_move == Side::Attacker, children: Vec::new(), open: false });
    while let Some(mut p) = stack.pop() {
        let me = index[&p.key];
        let or_node = p.side_to_move == Side::Attacker;
        let mut children = Vec::new();
        let mut open = false;
        for m in p.tsume_moves(ctx) {
            let u = p.do_move(ctx, m);
            // 攻め方の手番では証明済みの子だけ、玉方の手番では全応手をたどる
            let follow = !or_node || is_proven(&p);
            if follow {
                let ci = match index.get(&p.key) {
                    Some(&i) => i,
                    None => {
                        if nodes.len() >= NODE_LIMIT {
                            return Err("証明が大きすぎて取り出せません".into());
                        }
                        let i = nodes.len();
                        index.insert(p.key, i);
                        nodes.push(Node { key: p.key, or_node: !or_node, children: Vec::new(), open: false });
                        stack.push(p.clone());
                        i
                    }
                };
                children.push((m, ci));
            } else if !or_node {
                open = true;
            }
            p.undo_move(m, u);
        }
        nodes[me].children = children;
        nodes[me].open = open;
    }
    if std::env::var_os("TSUME_DEBUG").is_some() {
        let edges: usize = nodes.iter().map(|n| n.children.len()).sum();
        eprintln!("[調査] 証明の取り出し：局面 {} 件、辺 {} 本", nodes.len(), edges);
    }
    // 2. 詰みまでの手数の不動点計算
    const INF: u32 = u32::MAX;
    let mut dist = vec![INF; nodes.len()];
    loop {
        let mut changed = false;
        for i in 0..nodes.len() {
            let n = &nodes[i];
            let v = if n.or_node {
                n.children.iter().map(|&(_, c)| dist[c]).min().map_or(INF, |d| d.saturating_add(1))
            } else if n.open {
                INF
            } else if n.children.is_empty() {
                0 // 玉方に応手がない：詰み
            } else {
                n.children.iter().map(|&(_, c)| dist[c]).max().map_or(INF, |d| d.saturating_add(1))
            };
            if v < dist[i] {
                dist[i] = v;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    if dist[0] == INF {
        return Err("局面表から詰みの証明をたどれませんでした".into());
    }
    if dist[0] > max_depth {
        return Err("証明の手数が深さ上限を超えています".into());
    }
    // 3. 証明を組み立てる
    let mut dag = ProofDag { or_choice: HashMap::new(), len: HashMap::new() };
    for (i, n) in nodes.iter().enumerate() {
        if dist[i] == INF {
            continue;
        }
        dag.len.insert(n.key, dist[i]);
        if n.or_node {
            if let Some(&(m, _)) = n.children.iter().find(|&&(_, c)| dist[c] != INF && dist[c] + 1 == dist[i]) {
                dag.or_choice.insert(n.key, m);
            }
        }
    }
    Ok(dag)
}

/// 証明を独立に検査する。成功時は証明に含まれる局面数を返す。
pub fn verify(ctx: &Ctx, pos: &mut Position, dag: &ProofDag) -> Result<usize, String> {
    let mut done = HashSet::new();
    let mut in_progress = HashSet::new();
    ver(ctx, pos, dag, &mut done, &mut in_progress)?;
    Ok(done.len())
}

fn ver(
    ctx: &Ctx,
    pos: &mut Position,
    dag: &ProofDag,
    done: &mut HashSet<Key>,
    in_progress: &mut HashSet<Key>,
) -> Result<(), String> {
    let key = pos.key;
    if done.contains(&key) {
        return Ok(());
    }
    if !in_progress.insert(key) {
        return Err("証明中に同一局面の循環があります".into());
    }
    // 鍵の差分更新が一から計算した値と一致することも確かめる。
    if pos.compute_key(ctx) != key {
        return Err("局面の鍵が一致しません（内部エラー）".into());
    }
    let moves = pos.tsume_moves(ctx);
    if pos.side_to_move == Side::Attacker {
        let m = *dag
            .or_choice
            .get(&key)
            .ok_or("攻め方の手番で選択手がありません")?;
        if !moves.contains(&m) {
            return Err("証明中の攻め方の手が合法な王手ではありません".into());
        }
        let u = pos.do_move(ctx, m);
        let r = ver(ctx, pos, dag, done, in_progress);
        pos.undo_move(m, u);
        r?;
    } else if moves.is_empty() {
        if !pos.in_check(ctx, Side::Defender) {
            return Err("終端局面で玉方に王手がかかっていません".into());
        }
    } else {
        for m in moves {
            let u = pos.do_move(ctx, m);
            let r = ver(ctx, pos, dag, done, in_progress);
            pos.undo_move(m, u);
            r?;
        }
    }
    in_progress.remove(&key);
    done.insert(key);
    Ok(())
}

impl ProofDag {
    /// 玉方の手番の局面で、各応手と、その応手の後の詰みまでの手数（証明内）を返す。
    /// 証明は玉方の全応手を含むため、通常はすべての応手に手数が付く。
    pub fn replies(&self, ctx: &Ctx, pos: &mut Position) -> Vec<(Move, Option<u32>)> {
        pos.tsume_moves(ctx)
            .into_iter()
            .map(|m| {
                let u = pos.do_move(ctx, m);
                let l = self.len.get(&pos.key).copied();
                pos.undo_move(m, u);
                (m, l)
            })
            .collect()
    }

    /// 表示用の主手順。攻め方は取り出し時に選んだ王手（調べた範囲で短い手、同じなら成）、
    /// 玉方は証明内で最長の応手を選ぶ。真の最短・最長ではない。
    /// pos は手順の終局面まで進めた状態で返す。
    pub fn main_line(&self, ctx: &Ctx, pos: &mut Position) -> Vec<Move> {
        let mut line = Vec::new();
        loop {
            let m = if pos.side_to_move == Side::Attacker {
                match self.or_choice.get(&pos.key) {
                    Some(&m) => m,
                    None => break,
                }
            } else {
                let mut best: Option<(u32, Move)> = None;
                for m in pos.tsume_moves(ctx) {
                    let u = pos.do_move(ctx, m);
                    let l = self.len.get(&pos.key).copied().unwrap_or(0);
                    pos.undo_move(m, u);
                    if best.map_or(true, |(bl, _)| l > bl) {
                        best = Some((l, m));
                    }
                }
                match best {
                    Some((_, m)) => m,
                    None => break,
                }
            };
            pos.do_move(ctx, m);
            line.push(m);
        }
        line
    }
}

/// 不詰の証拠を作って検査する。成功時は証拠に含まれる局面数を返す。
///
/// 証拠は次を満たす局面の集合 S（根を含む）：
/// - S 内の攻め方の局面：すべての王手の行き先が S 内（王手がなければ条件を満たす）
/// - S 内の玉方の局面：少なくとも一つの合法な応手の行き先が S 内
/// このとき玉方は S の中に留まり続けられ、攻め方は詰ませられない
/// （有限集合内を無限に進むため同一局面が繰り返され、千日手で詰みと認めない）。
/// 集合は局面表で不詰とされた局面から集め、最後に条件を満たさない局面を
/// 除去し切る（不動点計算）ことで、暫定の不詰を誤って流用していても健全に判定する。
/// 応手に不詰の記録がない玉方の局面では、retry（探索の再実行）で記録を作り直してから選ぶ。
pub fn verify_disproof(
    ctx: &Ctx,
    pos: &mut Position,
    is_disproven: &dyn Fn(&Position) -> bool,
    retry: &dyn Fn(&Position, &[Key]),
    node_limit: usize,
) -> Result<usize, String> {
    let mut g = DisproofGraph {
        ctx,
        is_disproven,
        retry,
        path: Vec::new(),
        node_limit,
        nodes: HashMap::new(),
        failed: HashSet::new(),
    };
    let root = pos.key;
    if !g.collect(pos)? {
        return Err("不詰の証拠を集められませんでした".into());
    }
    // 不動点計算：条件を満たさない局面を除去する。
    let mut alive: HashSet<Key> = g.nodes.keys().copied().collect();
    loop {
        let dead: Vec<Key> = alive
            .iter()
            .copied()
            .filter(|k| {
                let n = &g.nodes[k];
                if n.or_node {
                    !n.children.iter().all(|c| alive.contains(c))
                } else {
                    !n.children.iter().any(|c| alive.contains(c))
                }
            })
            .collect();
        if dead.is_empty() {
            break;
        }
        for k in dead {
            alive.remove(&k);
        }
    }
    if alive.contains(&root) {
        Ok(alive.len())
    } else {
        Err("不詰の証拠が閉じていません".into())
    }
}

struct DisproofNode {
    or_node: bool,
    /// OR：すべての王手の行き先。AND：証拠として採用した応手の行き先。
    children: Vec<Key>,
}

struct DisproofGraph<'a> {
    ctx: &'a Ctx,
    is_disproven: &'a dyn Fn(&Position) -> bool,
    retry: &'a dyn Fn(&Position, &[Key]),
    /// 根から現在の局面の手前までの局面。
    path: Vec<Key>,
    node_limit: usize,
    nodes: HashMap<Key, DisproofNode>,
    failed: HashSet<Key>,
}

impl DisproofGraph<'_> {
    /// 局面を証拠に加える。加えられなければ false。
    /// 処理中（祖先）の局面への循環は、この段階では成功として扱い、不動点計算で検査する。
    fn collect(&mut self, pos: &mut Position) -> Result<bool, String> {
        let key = pos.key;
        if self.nodes.contains_key(&key) {
            return Ok(true);
        }
        if self.failed.contains(&key) {
            return Ok(false);
        }
        if self.nodes.len() >= self.node_limit {
            return Err("不詰の証拠が大きすぎます".into());
        }
        let ctx = self.ctx;
        let or_node = pos.side_to_move == Side::Attacker;
        let moves = pos.tsume_moves(ctx);
        if !or_node && moves.is_empty() {
            self.failed.insert(key);
            return Ok(false); // 詰み
        }
        self.nodes.insert(key, DisproofNode { or_node, children: Vec::new() });
        self.path.push(key);
        let r = self.collect_children(pos, or_node, moves);
        self.path.pop();
        let (ok, children) = r?;
        if ok {
            self.nodes.get_mut(&key).unwrap().children = children;
        } else {
            self.nodes.remove(&key);
            self.failed.insert(key);
        }
        Ok(ok)
    }

    fn collect_children(
        &mut self,
        pos: &mut Position,
        or_node: bool,
        moves: Vec<crate::position::Move>,
    ) -> Result<(bool, Vec<Key>), String> {
        let ctx = self.ctx;
        let mut children = Vec::new();
        let mut ok = true;
        if or_node {
            for m in moves {
                let u = pos.do_move(ctx, m);
                let ck = pos.key;
                let r = self.collect(pos);
                pos.undo_move(m, u);
                if !r? {
                    ok = false;
                    break;
                }
                children.push(ck);
            }
        } else {
            ok = false;
            // 局面表で不詰とされた応手を優先し、なければ他の応手も試す。
            let marks = |g: &Self, pos: &mut Position| -> Vec<(bool, crate::position::Move)> {
                moves
                    .iter()
                    .map(|&m| {
                        let u = pos.do_move(ctx, m);
                        let d = (g.is_disproven)(pos) || g.nodes.contains_key(&pos.key);
                        pos.undo_move(m, u);
                        (!d, m)
                    })
                    .collect()
            };
            let mut ordered = marks(self, pos);
            if ordered.iter().all(|x| x.0) {
                // 不詰の記録のある応手がない：この経路の上で探索し直して記録を作る
                let path = self.path[..self.path.len() - 1].to_vec();
                (self.retry)(pos, &path);
                ordered = marks(self, pos);
            }
            ordered.sort_by_key(|&(nd, _)| nd);
            for (not_disproven, m) in ordered {
                if not_disproven {
                    break; // 局面表で不詰と示されていない応手は辿らない（証拠の肥大化を防ぐ）
                }
                let u = pos.do_move(ctx, m);
                let ck = pos.key;
                let r = self.collect(pos);
                pos.undo_move(m, u);
                if r? {
                    children.push(ck);
                    ok = true;
                    break;
                }
            }
        }
        Ok((ok, children))
    }
}
