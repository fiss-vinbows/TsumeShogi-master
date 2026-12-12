//! 人間向けの棋譜文字列（例：「46龍、54玉、同玉、97成桂、93桂打、同と引」）を
//! 現局面の合法手と照合して Move に変換する。
//!
//! 照合は必ず合法手（詰将棋の手：攻め方は王手のみ）の中から行い、
//! 候補が一つに定まらない場合は推測せずエラーにする。

use crate::piece::*;
use crate::position::*;

/// 1手分の解析結果。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    /// None は「同」。
    dest: Option<Square>,
    /// 駒の名前（成駒は成った名前、例："龍"、"成桂"）。
    piece: String,
    modifiers: Vec<char>,
    promote: Option<bool>,
}

fn digit(c: char) -> Option<u8> {
    match c {
        '1'..='9' => Some(c as u8 - b'0'),
        '１'..='９' => Some((c as u32 - '１' as u32 + 1) as u8),
        '一' => Some(1),
        '二' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

/// 駒の名前 → (種類, 成っているか)。標準駒のみ。
fn piece_by_name(name: &str) -> Option<(KindId, bool)> {
    Some(match name {
        "玉" | "王" => (KING, false),
        "飛" => (ROOK, false),
        "龍" | "竜" => (ROOK, true),
        "角" => (BISHOP, false),
        "馬" => (BISHOP, true),
        "金" => (GOLD, false),
        "銀" => (SILVER, false),
        "成銀" | "全" => (SILVER, true),
        "桂" => (KNIGHT, false),
        "成桂" | "圭" => (KNIGHT, true),
        "香" => (LANCE, false),
        "成香" | "杏" => (LANCE, true),
        "歩" => (PAWN, false),
        "と" => (PAWN, true),
        _ => return None,
    })
}

fn parse_token(t: &str) -> Result<Token, String> {
    let cs: Vec<char> = t.trim().trim_start_matches(['▲', '△', '☗', '☖']).chars().collect();
    let mut i;
    let dest = if cs.first() == Some(&'同') {
        i = 1;
        while cs.get(i) == Some(&'　') || cs.get(i) == Some(&' ') {
            i += 1;
        }
        None
    } else {
        let f = cs.first().and_then(|&c| digit(c));
        let r = cs.get(1).and_then(|&c| digit(c));
        match (f, r) {
            (Some(f), Some(r)) => {
                i = 2;
                Some(make_sq(f, r))
            }
            _ => return Err(format!("「{t}」の到着点を読めません")),
        }
    };
    let rest: String = cs[i..].iter().collect();
    // 駒名（2文字の成駒名を優先）
    let piece = ["成桂", "成銀", "成香"]
        .iter()
        .find(|p| rest.starts_with(*p))
        .map(|p| p.to_string())
        .or_else(|| rest.chars().next().map(|c| c.to_string()))
        .ok_or_else(|| format!("「{t}」の駒名がありません"))?;
    if piece_by_name(&piece).is_none() {
        return Err(format!("「{t}」の駒名「{piece}」は未対応です"));
    }
    let mut tail: Vec<char> = rest[piece.len()..].chars().collect();
    let mut promote = None;
    if tail.ends_with(&['不', '成']) {
        promote = Some(false);
        tail.truncate(tail.len() - 2);
    } else if tail.last() == Some(&'成') {
        promote = Some(true);
        tail.pop();
    } else if tail.ends_with(&['生']) {
        promote = Some(false);
        tail.pop();
    }
    for &c in &tail {
        if !"打引寄上直右左行入".contains(c) {
            return Err(format!("「{t}」の「{c}」は未対応の表記です"));
        }
    }
    Ok(Token {
        dest,
        piece,
        modifiers: tail,
        promote,
    })
}

/// 局面 pos で1手を解釈する。prev_to は直前の手の到着点（「同」用）。
pub fn resolve_move(ctx: &Ctx, pos: &mut Position, text: &str, prev_to: Option<Square>) -> Result<Move, String> {
    let tok = parse_token(text)?;
    let dest = match tok.dest {
        Some(d) => d,
        None => prev_to.ok_or_else(|| format!("「{text}」：直前の手がないのに「同」です"))?,
    };
    let (kind, promoted) = piece_by_name(&tok.piece).unwrap();
    let side = pos.side_to_move;
    let is_drop_mark = tok.modifiers.contains(&'打');
    let mut cands: Vec<Move> = pos
        .tsume_moves(ctx)
        .into_iter()
        .filter(|m| m.to == dest && m.kind == kind)
        .filter(|m| match m.from {
            // 盤上の駒：表記の成り状態は移動前の状態
            Some(f) => !is_drop_mark && pos.board[f as usize].map(|p| p.promoted) == Some(promoted),
            None => !promoted,
        })
        .collect();
    // 成・不成：明記がなければ「成らない手」とする（成れる場面では通常「不成」と書かれるが、
    // 省略された場合でも成る手と取り違えないよう、成る手は「成」の明記を必須にする）。
    match tok.promote {
        Some(p) => cands.retain(|m| m.promote == p),
        None => cands.retain(|m| !m.promote),
    }
    // 打の明記がなく、盤上の駒の移動と駒打ちの両方が可能なら、慣例どおり移動とする。
    if !is_drop_mark && cands.iter().any(|m| m.from.is_some()) {
        cands.retain(|m| m.from.is_some());
    }
    // 方向の修飾（引・寄・上・直・右・左）で絞り込む。
    for &md in &tok.modifiers {
        if md == '打' {
            continue;
        }
        cands.retain(|m| match m.from {
            None => false,
            Some(f) => {
                // 所有者から見た前方向を正にした段の変化、右方向を正にした筋の変化
                let (dr, df) = {
                    let dr = sq_rank(dest) as i8 - sq_rank(f) as i8;
                    let df = sq_file(dest) as i8 - sq_file(f) as i8;
                    match side {
                        Side::Attacker => (-dr, -df),
                        Side::Defender => (dr, df),
                    }
                };
                match md {
                    '上' | '行' | '入' => dr > 0,
                    '引' => dr < 0,
                    '寄' => dr == 0,
                    '直' => dr > 0 && df == 0,
                    // 右・左は移動元の相対位置（移動する駒が他の候補より右／左にある）
                    _ => true,
                }
            }
        });
    }
    if tok.modifiers.iter().any(|c| *c == '右' || *c == '左') && cands.len() > 1 {
        let key = |m: &Move| {
            let f = sq_file(m.from.unwrap()) as i8;
            if side == Side::Attacker { -f } else { f }
        };
        // 所有者から見て右にあるほど key が大きい
        let pick = if tok.modifiers.contains(&'右') {
            cands.iter().max_by_key(|m| key(m)).copied()
        } else {
            cands.iter().min_by_key(|m| key(m)).copied()
        };
        cands = pick.into_iter().collect();
    }
    match cands.len() {
        1 => Ok(cands[0]),
        0 => Err(format!("「{text}」に該当する合法手がありません")),
        n => Err(format!("「{text}」に該当する合法手が {n} 通りあり、一つに決まりません")),
    }
}

/// 読点・空白・改行で区切った手順文字列を変換する。「まで…」以降は無視する。
pub fn resolve_line(ctx: &Ctx, root: &Position, text: &str) -> Result<Vec<Move>, String> {
    let body = text.split("まで").next().unwrap_or("");
    let mut pos = root.clone();
    let mut prev = None;
    let mut out = Vec::new();
    for tok in body
        .split(|c: char| c == '、' || c == ',' || c == '，' || c.is_whitespace())
        .filter(|s| !s.trim().is_empty())
    {
        let m = resolve_move(ctx, &mut pos, tok, prev)
            .map_err(|e| format!("{}手目：{e}", out.len() + 1))?;
        pos.do_move(ctx, m);
        prev = Some(m.to);
        out.push(m);
    }
    Ok(out)
}
