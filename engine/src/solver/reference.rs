//! 小規模問題用の参照探索（深さ優先の反復深化、局面表なし）。
//!
//! 遅いが単純で、df-pn の結果と照合するために使う（仕様 段階3）。
//! 返す手数は「指定手数以内で詰む最短手数」であり、無駄合い込みの手数。

use std::collections::HashSet;

use crate::position::{Ctx, Key, Position};

/// max_plies 手以内の詰みを探す。詰めば最短手数、なければ None（その手数内で不詰）。
pub fn mate_length(ctx: &Ctx, root: &Position, max_plies: u32) -> Option<u32> {
    let mut pos = root.clone();
    let mut path = HashSet::new();
    (1..=max_plies)
        .step_by(2)
        .find(|&d| or_node(ctx, &mut pos, d, &mut path))
}

fn or_node(ctx: &Ctx, pos: &mut Position, d: u32, path: &mut HashSet<Key>) -> bool {
    if d == 0 {
        return false;
    }
    path.insert(pos.key);
    let mut found = false;
    for m in pos.tsume_moves(ctx) {
        let u = pos.do_move(ctx, m);
        let ok = !path.contains(&pos.key) && and_node(ctx, pos, d - 1, path);
        pos.undo_move(m, u);
        if ok {
            found = true;
            break;
        }
    }
    path.remove(&pos.key);
    found
}

fn and_node(ctx: &Ctx, pos: &mut Position, d: u32, path: &mut HashSet<Key>) -> bool {
    let moves = pos.tsume_moves(ctx);
    if moves.is_empty() {
        return true;
    }
    if d == 0 {
        return false;
    }
    path.insert(pos.key);
    let mut all = true;
    for m in moves {
        let u = pos.do_move(ctx, m);
        let ok = !path.contains(&pos.key) && or_node(ctx, pos, d - 1, path);
        pos.undo_move(m, u);
        if !ok {
            all = false;
            break;
        }
    }
    path.remove(&pos.key);
    all
}

/// 局面 pos（手番に応じて攻め方／玉方）が d 手以内に詰むか（無駄合い込み）。
pub fn mates_within(ctx: &Ctx, root: &Position, d: u32) -> bool {
    let mut pos = root.clone();
    let mut path = HashSet::new();
    if pos.side_to_move == crate::piece::Side::Attacker {
        or_node(ctx, &mut pos, d, &mut path)
    } else {
        and_node(ctx, &mut pos, d, &mut path)
    }
}
