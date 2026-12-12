//! SFEN（USI の局面表記）と USI の指し手表記の変換。
//!
//! USI エンジン（cli/src/usi.rs）から使う。詰将棋として読むため、手番の側を攻め方、
//! 相手を玉方とする。後手番の局面は盤を180度回して先手番（攻め方が先手）として扱い、
//! 返す指し手は元の向きに戻す。標準駒だけに対応する（特殊駒は SFEN で表せない）。

use std::collections::BTreeMap;

use crate::position::{sq_file, sq_rank, Ctx, Move};
use crate::problem::{BoardItem, ProblemJson, RulesJson};

/// 玉方の持駒の決め方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefenderHand {
    /// SFEN に書かれた持駒をそのまま使う（総枚数を盤上と両者の持駒の合計に減らす）
    FromSfen,
    /// 盤上と攻め方の持駒以外の残り全部（詰将棋の通例。SFEN の玉方の持駒は無視する）
    Remaining,
}

/// 盤の1マスの駒（SFEN の向き。先手 = true）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sq {
    black: bool,
    /// 成る前の駒の文字（大文字：P L N S G B R K）
    ch: char,
    promoted: bool,
}

/// 読み込んだ局面（SFEN の向き）。
struct Board {
    /// [筋-1][段-1]
    sq: [[Option<Sq>; 9]; 9],
    /// 持駒 [先手, 後手]：文字 → 枚数
    hands: [BTreeMap<char, i64>; 2],
    black_to_move: bool,
}

/// SFEN から変換した詰将棋の問題。
pub struct SfenProblem {
    pub problem: ProblemJson,
    /// 後手番の局面を回転して読んだか（指し手を返すときに戻す）
    pub flipped: bool,
}

fn piece_id(ch: char) -> Option<&'static str> {
    Some(match ch {
        'P' => "pawn",
        'L' => "lance",
        'N' => "knight",
        'S' => "silver",
        'G' => "gold",
        'B' => "bishop",
        'R' => "rook",
        'K' => "king",
        _ => return None,
    })
}

fn can_promote(ch: char) -> bool {
    matches!(ch, 'P' | 'L' | 'N' | 'S' | 'B' | 'R')
}

/// USI の升目（"7g" など）を (筋, 段) に直す。
fn parse_usi_square(s: &[u8]) -> Result<(u8, u8), String> {
    if s.len() != 2 || !(b'1'..=b'9').contains(&s[0]) || !(b'a'..=b'i').contains(&s[1]) {
        return Err(format!("升目の表記が不正です：{}", String::from_utf8_lossy(s)));
    }
    Ok((s[0] - b'0', s[1] - b'a' + 1))
}

fn parse_board(sfen: &[&str]) -> Result<Board, String> {
    if sfen.len() < 3 {
        return Err("SFEN は「盤面 手番 持駒」の3項目以上が必要です".into());
    }
    let mut b = Board { sq: [[None; 9]; 9], hands: [BTreeMap::new(), BTreeMap::new()], black_to_move: true };
    let rows: Vec<&str> = sfen[0].split('/').collect();
    if rows.len() != 9 {
        return Err(format!("盤面の段の数が9ではありません（{}段）", rows.len()));
    }
    for (r, row) in rows.iter().enumerate() {
        // 各段は9筋から1筋の順に書かれる
        let mut file: i32 = 9;
        let mut promoted = false;
        for c in row.chars() {
            if let Some(n) = c.to_digit(10) {
                if promoted || n == 0 {
                    return Err(format!("{}段目の表記が不正です", r + 1));
                }
                file -= n as i32;
            } else if c == '+' {
                promoted = true;
            } else {
                let up = c.to_ascii_uppercase();
                if piece_id(up).is_none() {
                    return Err(format!("駒の文字 {c} は未対応です"));
                }
                if file < 1 {
                    return Err(format!("{}段目の駒が多すぎます", r + 1));
                }
                if promoted && !can_promote(up) {
                    return Err(format!("駒 {c} は成れない駒です"));
                }
                b.sq[file as usize - 1][r] = Some(Sq { black: c.is_ascii_uppercase(), ch: up, promoted });
                promoted = false;
                file -= 1;
            }
        }
        if file != 0 || promoted {
            return Err(format!("{}段目の筋の数が9ではありません", r + 1));
        }
    }
    b.black_to_move = match sfen[1] {
        "b" => true,
        "w" => false,
        s => return Err(format!("手番 {s} が不正です（b または w）")),
    };
    if sfen[2] != "-" {
        let mut count: i64 = 0;
        for c in sfen[2].chars() {
            if let Some(n) = c.to_digit(10) {
                count = count * 10 + n as i64;
            } else {
                let up = c.to_ascii_uppercase();
                if piece_id(up).is_none() || up == 'K' {
                    return Err(format!("持駒の文字 {c} は未対応です"));
                }
                let side = if c.is_ascii_uppercase() { 0 } else { 1 };
                *b.hands[side].entry(up).or_insert(0) += count.max(1);
                count = 0;
            }
        }
        if count != 0 {
            return Err("持駒の表記が数字で終わっています".into());
        }
    }
    Ok(b)
}

/// USI の指し手を1手進める（合法性は調べない。詰将棋の局面に直すためだけに使う）。
fn apply_usi_move(b: &mut Board, mv: &str) -> Result<(), String> {
    let s = mv.as_bytes();
    let me = if b.black_to_move { 0 } else { 1 };
    if s.len() == 4 && s[1] == b'*' {
        let ch = (s[0] as char).to_ascii_uppercase();
        let (f, r) = parse_usi_square(&s[2..4])?;
        let n = b.hands[me].get(&ch).copied().unwrap_or(0);
        if n <= 0 || b.sq[f as usize - 1][r as usize - 1].is_some() {
            return Err(format!("指し手 {mv} を進められません"));
        }
        b.hands[me].insert(ch, n - 1);
        b.sq[f as usize - 1][r as usize - 1] = Some(Sq { black: b.black_to_move, ch, promoted: false });
    } else if s.len() == 4 || (s.len() == 5 && s[4] == b'+') {
        let (ff, fr) = parse_usi_square(&s[0..2])?;
        let (tf, tr) = parse_usi_square(&s[2..4])?;
        let p = match b.sq[ff as usize - 1][fr as usize - 1] {
            Some(p) if p.black == b.black_to_move => p,
            _ => return Err(format!("指し手 {mv} を進められません（動かす駒がない）")),
        };
        if let Some(cap) = b.sq[tf as usize - 1][tr as usize - 1] {
            if cap.black == b.black_to_move || cap.ch == 'K' {
                return Err(format!("指し手 {mv} を進められません"));
            }
            *b.hands[me].entry(cap.ch).or_insert(0) += 1;
        }
        b.sq[ff as usize - 1][fr as usize - 1] = None;
        b.sq[tf as usize - 1][tr as usize - 1] = Some(Sq { promoted: p.promoted || s.len() == 5, ..p });
    } else {
        return Err(format!("指し手の表記が不正です：{mv}"));
    }
    b.black_to_move = !b.black_to_move;
    Ok(())
}

/// 「position」コマンドの引数（"sfen ... [moves ...]"）を詰将棋の問題に直す。
/// 手番の側を攻め方とする。"startpos" は詰将棋の局面ではないので受け付けない。
pub fn problem_from_position(args: &[&str], hand: DefenderHand, mudaai: &str) -> Result<SfenProblem, String> {
    let (sfen, moves): (&[&str], &[&str]) = match args.first() {
        Some(&"sfen") => {
            let rest = &args[1..];
            match rest.iter().position(|&a| a == "moves") {
                Some(i) => (&rest[..i], &rest[i + 1..]),
                None => (rest, &[]),
            }
        }
        Some(&"startpos") => return Err("平手の初期局面（startpos）は詰将棋の局面として扱えません".into()),
        _ => return Err("position の後には sfen が必要です".into()),
    };
    let mut b = parse_board(sfen)?;
    for mv in moves {
        apply_usi_move(&mut b, mv)?;
    }
    let flipped = !b.black_to_move;
    // 攻め方（手番の側）を先手の向きにそろえる
    let atk_black = b.black_to_move;
    let mut board = Vec::new();
    let mut counts: BTreeMap<&'static str, i64> = BTreeMap::new();
    let mut attacker_king = false;
    for f in 1..=9u8 {
        for r in 1..=9u8 {
            if let Some(p) = b.sq[f as usize - 1][r as usize - 1] {
                let (tf, tr) = if flipped { (10 - f, 10 - r) } else { (f, r) };
                let attacker = p.black == atk_black;
                let id = piece_id(p.ch).unwrap();
                if p.ch == 'K' {
                    attacker_king |= attacker;
                } else {
                    *counts.entry(id).or_insert(0) += 1;
                }
                board.push(BoardItem {
                    square: [tf, tr],
                    side: if attacker { "attacker" } else { "defender" }.into(),
                    piece: id.into(),
                    promoted: p.promoted,
                });
            }
        }
    }
    let (ai, di) = if atk_black { (0, 1) } else { (1, 0) };
    let mut attacker_hand = BTreeMap::new();
    for (&ch, &n) in &b.hands[ai] {
        if n > 0 {
            attacker_hand.insert(piece_id(ch).unwrap().to_string(), n);
            *counts.entry(piece_id(ch).unwrap()).or_insert(0) += n;
        }
    }
    let mut standard_inventory = BTreeMap::new();
    if hand == DefenderHand::FromSfen {
        for (&ch, &n) in &b.hands[di] {
            *counts.entry(piece_id(ch).unwrap()).or_insert(0) += n;
        }
        // 玉方の持駒が SFEN のとおりになるよう、一般駒の総枚数を合計に減らす
        for id in ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"] {
            standard_inventory.insert(id.to_string(), counts.get(id).copied().unwrap_or(0));
        }
    }
    Ok(SfenProblem {
        problem: ProblemJson {
            rules: RulesJson {
                id: "standard-tsume-with-custom-pieces".into(),
                version: 1,
                board_size: [9, 9],
                turn: "attacker".into(),
                attacker_king,
                continuous_check: true,
                pawn_drop_mate: "forbidden".into(),
                dead_end_move_or_drop: "forbidden".into(),
                repetition: "not_mate".into(),
                mudaai: mudaai.into(),
                defender_hand: "remaining_inventory".into(),
            },
            standard_piece_set: "shogi-standard-v1".into(),
            custom_pieces: Vec::new(),
            custom_inventory: BTreeMap::new(),
            standard_inventory,
            board,
            attacker_hand,
        },
        flipped,
    })
}

/// 指し手を USI の表記にする（flipped なら盤を180度戻す）。
pub fn move_to_usi(ctx: &Ctx, m: Move, flipped: bool) -> String {
    let sq = |s: u8| {
        let (f, r) = (sq_file(s), sq_rank(s));
        let (f, r) = if flipped { (10 - f, 10 - r) } else { (f, r) };
        format!("{}{}", f, (b'a' + r - 1) as char)
    };
    match m.from {
        Some(from) => format!("{}{}{}", sq(from), sq(m.to), if m.promote { "+" } else { "" }),
        None => {
            let ch = match ctx.kinds[m.kind as usize].id.as_str() {
                "pawn" => 'P',
                "lance" => 'L',
                "knight" => 'N',
                "silver" => 'S',
                "gold" => 'G',
                "bishop" => 'B',
                "rook" => 'R',
                _ => '?',
            };
            format!("{ch}*{}", sq(m.to))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::make_sq;
    use crate::problem::{load_problem, parse_document};

    /// 報告問題（玉1二・持駒 飛飛銀桂）の問題ファイルから作った初期局面の鍵
    fn reference_key() -> u64 {
        let doc = parse_document(include_str!("../../problems/regress_01_hisha2.json")).unwrap();
        load_problem(&doc.problem).unwrap().position.key as u64
    }

    fn key_of(position: &str, hand: DefenderHand) -> (u64, bool) {
        let args: Vec<&str> = position.split_whitespace().collect();
        let sp = problem_from_position(&args, hand, "exclude").unwrap();
        (load_problem(&sp.problem).unwrap().position.key as u64, sp.flipped)
    }

    #[test]
    fn sfen_matches_problem_file() {
        let k = reference_key();
        // 先手番：玉方の持駒を SFEN に書いた場合
        let s = "sfen 9/8k/9/9/9/9/9/9/9 b 2RSN2b4g3s3n4l18p 1";
        assert_eq!(key_of(s, DefenderHand::FromSfen), (k, false));
        // 玉方の持駒を省いても、残り全部とする設定なら同じ局面
        assert_eq!(key_of("sfen 9/8k/9/9/9/9/9/9/9 b 2RSN 1", DefenderHand::Remaining), (k, false));
        // 後手番（盤を180度回した局面）
        let w = "sfen 9/9/9/9/9/9/9/K8/9 w 2B4G3S3N4L18P2rsn 1";
        assert_eq!(key_of(w, DefenderHand::FromSfen), (k, true));
    }

    #[test]
    fn sfen_moves_are_applied() {
        // 攻め方が飛を打ち、玉が逃げた後の局面を、指し手付きと盤面だけの2通りで与える
        let a = key_of("sfen 9/8k/9/9/9/9/9/9/9 b 2RSN2b4g3s3n4l18p 1 moves R*1d 1b2a", DefenderHand::FromSfen);
        let b = key_of("sfen 7k1/9/9/8R/9/9/9/9/9 b RSN2b4g3s3n4l18p 3", DefenderHand::FromSfen);
        assert_eq!(a, b);
    }

    #[test]
    fn sfen_rejects_bad_input() {
        let bad = |s: &str| {
            let args: Vec<&str> = s.split_whitespace().collect();
            problem_from_position(&args, DefenderHand::FromSfen, "exclude").is_err()
        };
        assert!(bad("startpos"));
        assert!(bad("sfen 9/8k/9/9/9/9/9/9 b - 1"));
        assert!(bad("sfen 9/8k/9/9/9/9/9/9/9 x - 1"));
        assert!(bad("sfen 9/8k/9/9/9/9/9/9/9 b 2X 1"));
        // 総枚数を超える持駒は問題の読み込みで拒否される
        let args: Vec<&str> = "sfen 9/8k/9/9/9/9/9/9/9 b 3R 1".split_whitespace().collect();
        let sp = problem_from_position(&args, DefenderHand::FromSfen, "exclude").unwrap();
        assert!(load_problem(&sp.problem).is_err());
    }

    #[test]
    fn usi_move_text() {
        let doc = parse_document(include_str!("../../problems/regress_01_hisha2.json")).unwrap();
        let ctx = load_problem(&doc.problem).unwrap().ctx;
        let rook = ctx.kinds.iter().position(|k| k.id == "rook").unwrap() as crate::piece::KindId;
        let drop = Move { from: None, to: make_sq(1, 4), kind: rook, promote: false };
        assert_eq!(move_to_usi(&ctx, drop, false), "R*1d");
        assert_eq!(move_to_usi(&ctx, drop, true), "R*9f");
        let mv = Move { from: Some(make_sq(1, 4)), to: make_sq(1, 2), kind: rook, promote: true };
        assert_eq!(move_to_usi(&ctx, mv, false), "1d1b+");
    }
}
