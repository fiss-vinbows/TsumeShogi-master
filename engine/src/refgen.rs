//! 段階2の参照実装による合法手生成（テスト専用）。
//!
//! 能力データ（MoveElem）を毎回そのまま解釈する、遅いが単純な実装。
//! 高速版（position.rs）の合法手・王手の判定がこれと一致することを確認するために使う
//! （仕様 15.2「標準駒用の高速処理と特殊駒用の汎用処理は同じ合法性判定の契約に従わせる」）。

use crate::piece::*;
use crate::position::*;

pub fn ref_is_attacked(ctx: &Ctx, pos: &Position, sq: Square, by: Side) -> bool {
    (0..SQUARES as Square).any(|from| {
        matches!(pos.board[from as usize], Some(p) if p.side == by && piece_attacks(ctx, pos, from, p, sq))
    })
}

fn piece_attacks(ctx: &Ctx, pos: &Position, from: Square, p: Piece, target: Square) -> bool {
    let df = sq_file(target) as i8 - sq_file(from) as i8;
    let dr = sq_rank(target) as i8 - sq_rank(from) as i8;
    for e in ctx.kinds[p.kind as usize].movement_of(p.promoted) {
        match e {
            MoveElem::Leap { offsets, purpose } => {
                if purpose.capture() && offsets.iter().any(|&o| to_board_delta(p.side, o) == (df, dr)) {
                    return true;
                }
            }
            MoveElem::Ray { directions, min_steps, max_steps, purpose, screens } => {
                if !purpose.capture() {
                    continue;
                }
                for &d in directions {
                    let (ddf, ddr) = to_board_delta(p.side, d);
                    let k = if ddf != 0 {
                        if df % ddf != 0 {
                            continue;
                        }
                        df / ddf
                    } else {
                        if df != 0 || ddr == 0 || dr % ddr != 0 {
                            continue;
                        }
                        dr / ddr
                    };
                    if k < 1 || ddr * k != dr || ddf * k != df || (k as u8) < *min_steps {
                        continue;
                    }
                    if max_steps.map_or(false, |m| k as u8 > m) {
                        continue;
                    }
                    let mut cnt = 0u8;
                    let mut s = from;
                    for _ in 1..k {
                        s = offset_sq(s, ddf, ddr).unwrap();
                        if pos.board[s as usize].is_some() {
                            cnt += 1;
                        }
                    }
                    if cnt == *screens {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn ref_in_check(ctx: &Ctx, pos: &Position, side: Side) -> bool {
    let k = pos.board.iter().position(|p| {
        matches!(p, Some(p) if p.side == side && ctx.kinds[p.kind as usize].is_king)
    });
    match k {
        Some(k) => ref_is_attacked(ctx, pos, k as Square, side.opp()),
        None => false,
    }
}

fn ref_pseudo(ctx: &Ctx, pos: &Position) -> Vec<Move> {
    let side = pos.side_to_move;
    let mut out = Vec::new();
    for from in 0..SQUARES as Square {
        let p = match pos.board[from as usize] {
            Some(p) if p.side == side => p,
            _ => continue,
        };
        let kd = &ctx.kinds[p.kind as usize];
        let mut seen = [false; SQUARES];
        for e in kd.movement_of(p.promoted) {
            let mut land = |to: Square, q: bool, c: bool| match pos.board[to as usize] {
                None if q => seen[to as usize] = true,
                Some(x) if c && x.side != side => seen[to as usize] = true,
                _ => {}
            };
            match e {
                MoveElem::Leap { offsets, purpose } => {
                    for &o in offsets {
                        let (df, dr) = to_board_delta(side, o);
                        if let Some(to) = offset_sq(from, df, dr) {
                            land(to, purpose.quiet(), purpose.capture());
                        }
                    }
                }
                MoveElem::Ray { directions, min_steps, max_steps, purpose, screens } => {
                    for &d in directions {
                        let (df, dr) = to_board_delta(side, d);
                        let (mut s, mut k, mut cnt) = (from, 0u8, 0u8);
                        while let Some(n) = offset_sq(s, df, dr) {
                            s = n;
                            k += 1;
                            if max_steps.map_or(false, |m| k > m) {
                                break;
                            }
                            if cnt == *screens && k >= *min_steps {
                                land(s, purpose.quiet(), purpose.capture());
                            }
                            if pos.board[s as usize].is_some() {
                                cnt += 1;
                                if cnt > *screens {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        for to in 0..SQUARES as Square {
            if !seen[to as usize] {
                continue;
            }
            let base = Move { from: Some(from), to, kind: p.kind, promote: false };
            if !p.promoted && kd.can_promote() && (in_zone(side, from) || in_zone(side, to)) {
                out.push(Move { promote: true, ..base });
            }
            if !ctx.is_dead_square(p.kind, p.promoted, side, to) {
                out.push(base);
            }
        }
    }
    for kind in 0..ctx.kind_count() {
        if pos.hands[side.idx()][kind] == 0 || !ctx.kinds[kind].can_drop {
            continue;
        }
        let kind = kind as KindId;
        for to in 0..SQUARES as Square {
            if pos.board[to as usize].is_some() || ctx.is_dead_square(kind, false, side, to) {
                continue;
            }
            if ctx.kinds[kind as usize].is_pawn
                && (1..=9).any(|r| matches!(pos.board[make_sq(sq_file(to), r) as usize],
                    Some(p) if p.side == side && !p.promoted && ctx.kinds[p.kind as usize].is_pawn))
            {
                continue;
            }
            out.push(Move { from: None, to, kind, promote: false });
        }
    }
    out
}

fn ref_has_legal(ctx: &Ctx, pos: &mut Position) -> bool {
    let side = pos.side_to_move;
    ref_pseudo(ctx, pos).into_iter().any(|m| ref_is_legal(ctx, pos, side, m))
}

fn ref_is_legal(ctx: &Ctx, pos: &mut Position, side: Side, m: Move) -> bool {
    let u = pos.do_move(ctx, m);
    let mut ok = !ref_in_check(ctx, pos, side);
    if ok && m.from.is_none() && ctx.kinds[m.kind as usize].is_pawn
        && ref_in_check(ctx, pos, side.opp()) && !ref_has_legal(ctx, pos)
    {
        ok = false;
    }
    pos.undo_move(m, u);
    ok
}

/// 参照実装による詰将棋の手（攻め方は王手のみ）。
pub fn ref_tsume_moves(ctx: &Ctx, pos: &mut Position) -> Vec<Move> {
    let side = pos.side_to_move;
    let legal: Vec<Move> = ref_pseudo(ctx, pos)
        .into_iter()
        .filter(|&m| ref_is_legal(ctx, pos, side, m))
        .collect();
    if side == Side::Defender {
        return legal;
    }
    legal
        .into_iter()
        .filter(|&m| {
            let u = pos.do_move(ctx, m);
            let c = ref_in_check(ctx, pos, side.opp());
            pos.undo_move(m, u);
            c
        })
        .collect()
}
