//! 人間向けの指し手表記（例：▲２二金打、△同玉）。

use crate::piece::Side;
use crate::position::*;

const FILE_CHARS: [&str; 9] = ["１", "２", "３", "４", "５", "６", "７", "８", "９"];
const RANK_CHARS: [&str; 9] = ["一", "二", "三", "四", "五", "六", "七", "八", "九"];

pub fn square_name(sq: Square) -> String {
    format!(
        "{}{}",
        FILE_CHARS[sq_file(sq) as usize - 1],
        RANK_CHARS[sq_rank(sq) as usize - 1]
    )
}

/// 指す前の局面 pos での指し手 m を表記する。prev_to は直前の手の到着点（「同」表記用）。
pub fn move_name(ctx: &Ctx, pos: &Position, m: Move, prev_to: Option<Square>) -> String {
    let side = pos.side_to_move;
    let mark = if side == Side::Attacker { "▲" } else { "△" };
    let dest = if prev_to == Some(m.to) {
        "同".to_string()
    } else {
        square_name(m.to)
    };
    let kd = &ctx.kinds[m.kind as usize];
    match m.from {
        None => format!("{mark}{dest}{}打", kd.symbol),
        Some(from) => {
            let p = pos.board[from as usize].expect("移動元に駒がありません");
            let mut s = format!("{mark}{dest}{}", move_piece_name(kd, p.promoted));
            if m.promote {
                s.push('成');
            } else if !p.promoted
                && kd.can_promote()
                && (in_zone(side, from) || in_zone(side, m.to))
            {
                s.push_str("不成");
            }
            s.push_str(&format!("({}{})", sq_file(from), sq_rank(from)));
            s
        }
    }
}

/// 手順全体を表記する。pos は手順開始局面（変更しない）。
pub fn line_names(ctx: &Ctx, pos: &Position, line: &[Move]) -> Vec<String> {
    let mut p = pos.clone();
    let mut prev = None;
    let mut out = Vec::new();
    for &m in line {
        out.push(move_name(ctx, &p, m, prev));
        p.do_move(ctx, m);
        prev = Some(m.to);
    }
    out
}

/// 持ち駒の表記（例：「歩2、妃1」、なしは「なし」）。
pub fn hand_name(ctx: &Ctx, hand: &[u8]) -> String {
    let parts: Vec<String> = hand
        .iter()
        .enumerate()
        .filter(|(_, &c)| c > 0)
        .map(|(k, &c)| format!("{}{}", ctx.kinds[k].symbol, c))
        .collect();
    if parts.is_empty() {
        "なし".into()
    } else {
        parts.join("、")
    }
}

/// 棋譜に使う駒名。成った標準駒は「圭・全・杏」ではなく「成桂・成銀・成香」とする。
fn move_piece_name(kd: &crate::piece::KindDef, promoted: bool) -> &str {
    if promoted {
        match kd.id.as_str() {
            "knight" => "成桂",
            "silver" => "成銀",
            "lance" => "成香",
            _ => kd.symbol_of(true),
        }
    } else {
        kd.symbol_of(false)
    }
}
