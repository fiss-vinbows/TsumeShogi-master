//! 問題ファイル（tsume-project 形式 JSON）の読み込みと入力検査。
//! 形式は input/詰将棋AI_データ化コード例.txt の例に従う。
//! 対応範囲外の定義は黙って無視せず、理由を付けてエラーにする（仕様 第8節）。

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::piece::*;
use crate::position::*;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Document {
    pub format: String,
    pub format_version: u32,
    #[serde(default)]
    pub source: Value,
    pub problem: ProblemJson,
    #[serde(default)]
    pub reference: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProblemJson {
    pub rules: RulesJson,
    pub standard_piece_set: String,
    #[serde(default)]
    pub custom_pieces: Vec<CustomPieceJson>,
    #[serde(default)]
    pub custom_inventory: BTreeMap<String, i64>,
    /// 一般駒（標準駒）の総枚数を減らす指定（例：{"pawn": 16}）。通常の枚数を超える指定はできない。
    /// 特殊駒を使う代わりに一般駒を減らす場合に使う。省略した種類は通常の枚数。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub standard_inventory: BTreeMap<String, i64>,
    pub board: Vec<BoardItem>,
    #[serde(default)]
    pub attacker_hand: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RulesJson {
    pub id: String,
    pub version: u32,
    pub board_size: [u8; 2],
    pub turn: String,
    pub attacker_king: bool,
    pub continuous_check: bool,
    pub pawn_drop_mate: String,
    pub dead_end_move_or_drop: String,
    pub repetition: String,
    pub mudaai: String,
    pub defender_hand: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CustomPieceJson {
    pub id: String,
    pub name: String,
    pub symbol: String,
    #[serde(default)]
    pub promotion_to: Option<String>,
    pub captured_as: String,
    pub can_drop: bool,
    pub movement: Vec<MovementJson>,
    /// 成り。省略または type="none" で成れない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion: Option<PromotionJson>,
}

/// 特殊駒の成り。
/// - "none"：成れない
/// - "add"：成ると、通常の動きに movement の動きが加わる（追加型）
/// - "replace"：成ると、通常の動きは消え、movement の動きだけになる（消失型）
/// 成れる区域・強制成り（行き所のない場合）・取られると成る前に戻る点は一般駒と同じ。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PromotionJson {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub movement: Vec<MovementJson>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MovementJson {
    Ray {
        directions: Vec<[i8; 2]>,
        #[serde(default)]
        min_steps: Option<u8>,
        #[serde(default)]
        max_steps: Option<u8>,
        purpose: String,
        #[serde(default)]
        intervening_pieces: Option<InterveningJson>,
    },
    Leap {
        offsets: Vec<[i8; 2]>,
        purpose: String,
        #[serde(default)]
        ignore_intermediate: Option<bool>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InterveningJson {
    pub exact_count: u8,
    pub owner: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BoardItem {
    pub square: [u8; 2],
    pub side: String,
    pub piece: String,
    #[serde(default)]
    pub promoted: bool,
}

/// 指し手のJSON表現。座標は [筋, 段]。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct MoveJson {
    pub side: String,
    pub kind: String,
    pub piece: String,
    pub from: Option<[u8; 2]>,
    pub to: [u8; 2],
    pub promote: bool,
}

/// 読み込み済みの問題。探索開始時に固定される。
pub struct LoadedProblem {
    pub ctx: Ctx,
    pub position: Position,
}

fn expect_eq(field: &str, actual: &str, expected: &str) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "rules.{field} = \"{actual}\" には未対応です（対応値：\"{expected}\"）"
        ))
    }
}

fn parse_purpose(s: &str) -> Result<Purpose, String> {
    match s {
        "quiet" => Ok(Purpose::Quiet),
        "capture" => Ok(Purpose::Capture),
        "both" => Ok(Purpose::Both),
        _ => Err(format!("purpose \"{s}\" は未対応です（quiet / capture / both）")),
    }
}

fn parse_side(s: &str) -> Result<Side, String> {
    match s {
        "attacker" => Ok(Side::Attacker),
        "defender" => Ok(Side::Defender),
        _ => Err(format!("side \"{s}\" は未対応です（attacker / defender）")),
    }
}

pub fn side_name(side: Side) -> &'static str {
    match side {
        Side::Attacker => "attacker",
        Side::Defender => "defender",
    }
}

fn check_dir(d: [i8; 2], what: &str, id: &str) -> Result<(i8, i8), String> {
    if d == [0, 0] || d[0].abs() > 8 || d[1].abs() > 8 {
        return Err(format!("特殊駒 {id} の{what} {d:?} が不正です"));
    }
    Ok((d[0], d[1]))
}

/// 能力要素（JSON）を内部形式に直す。対応範囲外の定義はエラーにする。
fn parse_elems(list: &[MovementJson], id: &str) -> Result<Vec<MoveElem>, String> {
    let mut movement = Vec::new();
    for m in list {
        movement.push(match m {
            MovementJson::Ray {
                directions,
                min_steps,
                max_steps,
                purpose,
                intervening_pieces,
            } => {
                let screens = match intervening_pieces {
                    None => 0,
                    Some(iv) => {
                        if iv.owner != "either" {
                            return Err(format!(
                                "特殊駒 {id}：intervening_pieces.owner \"{}\" は未対応です（either のみ）",
                                iv.owner
                            ));
                        }
                        iv.exact_count
                    }
                };
                let min = min_steps.unwrap_or(1);
                if min == 0 || max_steps.map_or(false, |m| m < min) {
                    return Err(format!("特殊駒 {id}：min_steps / max_steps が不正です"));
                }
                if directions.is_empty() {
                    return Err(format!("特殊駒 {id}：directions が空です"));
                }
                let mut dirs = Vec::new();
                for &d in directions {
                    dirs.push(check_dir(d, "方向", id)?);
                }
                MoveElem::Ray {
                    directions: dirs,
                    min_steps: min,
                    max_steps: *max_steps,
                    purpose: parse_purpose(purpose)?,
                    screens,
                }
            }
            MovementJson::Leap {
                offsets,
                purpose,
                ignore_intermediate,
            } => {
                if *ignore_intermediate == Some(false) {
                    return Err(format!(
                        "特殊駒 {id}：経路を塞がれる跳躍（ignore_intermediate=false）は未対応です"
                    ));
                }
                if offsets.is_empty() {
                    return Err(format!("特殊駒 {id}：offsets が空です"));
                }
                let mut offs = Vec::new();
                for &o in offsets {
                    offs.push(check_dir(o, "オフセット", id)?);
                }
                MoveElem::Leap {
                    offsets: offs,
                    purpose: parse_purpose(purpose)?,
                }
            }
        });
    }
    Ok(movement)
}

fn convert_custom(c: &CustomPieceJson) -> Result<KindDef, String> {
    let id = &c.id;
    if c.promotion_to.is_some() {
        return Err(format!("特殊駒 {id}：成りは未対応です（promotion_to は null にしてください）"));
    }
    if &c.captured_as != id {
        return Err(format!("特殊駒 {id}：captured_as は自分自身の id のみ対応です"));
    }
    if c.symbol.trim().is_empty() {
        return Err(format!("特殊駒 {id}：表示文字が空です"));
    }
    if c.movement.is_empty() {
        return Err(format!("特殊駒 {id}：能力（movement）が空です"));
    }
    let movement = parse_elems(&c.movement, id)?;
    let (promoted_symbol, promoted_movement) = match &c.promotion {
        None => (None, None),
        Some(pr) => match pr.kind.as_str() {
            "none" => (None, None),
            "add" | "replace" => {
                let sym = pr.symbol.clone().unwrap_or_default();
                if sym.trim().is_empty() {
                    return Err(format!("特殊駒 {id}：成った後の表示文字が空です"));
                }
                if pr.movement.is_empty() {
                    return Err(format!("特殊駒 {id}：成った後の動き（promotion.movement）が空です"));
                }
                let extra = parse_elems(&pr.movement, id)?;
                let pm = if pr.kind == "add" {
                    movement.iter().cloned().chain(extra).collect()
                } else {
                    extra
                };
                (Some(sym), Some(pm))
            }
            other => {
                return Err(format!(
                    "特殊駒 {id}：promotion.type \"{other}\" は未対応です（none / add / replace）"
                ))
            }
        },
    };
    Ok(KindDef {
        id: id.clone(),
        name: c.name.clone(),
        symbol: c.symbol.clone(),
        promoted_symbol,
        movement,
        promoted_movement,
        can_drop: c.can_drop,
        is_king: false,
        is_pawn: false,
    })
}

fn kind_index(ctx_kinds: &[KindDef], id: &str) -> Option<KindId> {
    ctx_kinds.iter().position(|k| k.id == id).map(|i| i as KindId)
}

fn parse_square(sq: [u8; 2]) -> Result<Square, String> {
    if !(1..=9).contains(&sq[0]) || !(1..=9).contains(&sq[1]) {
        return Err(format!("座標 {sq:?} が盤外です"));
    }
    Ok(make_sq(sq[0], sq[1]))
}

/// JSON を読み込む。参考手順の木は手数分だけ入れ子が深くなる（寿で611段）ため、
/// serde_json の既定の入れ子上限（128段）を外して読む。呼び出し側は十分なスタックで実行すること。
pub fn parse_json_value(text: &str) -> Result<Value, String> {
    use serde::Deserialize;
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let v = Value::deserialize(&mut de).map_err(|e| format!("問題ファイルの形式エラー：{e}"))?;
    de.end().map_err(|e| format!("問題ファイルの形式エラー：{e}"))?;
    Ok(v)
}

pub fn parse_document(text: &str) -> Result<Document, String> {
    let doc: Document = serde_json::from_value(parse_json_value(text)?)
        .map_err(|e| format!("問題ファイルの形式エラー：{e}"))?;
    if doc.format != "tsume-project" {
        return Err(format!("format \"{}\" は未対応です", doc.format));
    }
    if doc.format_version != 1 {
        return Err(format!("format_version {} は未対応です", doc.format_version));
    }
    Ok(doc)
}

/// 問題を検査し、探索用の文脈と初期局面を作る。
pub fn load_problem(p: &ProblemJson) -> Result<LoadedProblem, String> {
    let r = &p.rules;
    if r.board_size != [9, 9] {
        return Err("盤の大きさは 9×9 のみ対応です".into());
    }
    expect_eq("turn", &r.turn, "attacker")?;
    if !r.continuous_check {
        return Err("rules.continuous_check = false には未対応です".into());
    }
    expect_eq("pawn_drop_mate", &r.pawn_drop_mate, "forbidden")?;
    expect_eq("dead_end_move_or_drop", &r.dead_end_move_or_drop, "forbidden")?;
    expect_eq("repetition", &r.repetition, "not_mate")?;
    // 無駄合いの扱い：exclude（無駄合いを除く、既定）／include（無駄合い込み）。
    // 通常の解答の探索（df-pn）は常に無駄合い込みで詰みを確認し、除く規則では続けて手数の検証で
    // 無駄合いを除いた手順を求める（画面の「解く」）。
    if r.mudaai != "include" && r.mudaai != "exclude" {
        return Err(format!("rules.mudaai \"{}\" は未対応です（include または exclude）", r.mudaai));
    }
    expect_eq("defender_hand", &r.defender_hand, "remaining_inventory")?;
    if p.standard_piece_set != "shogi-standard-v1" {
        return Err(format!("standard_piece_set \"{}\" は未対応です", p.standard_piece_set));
    }

    // 駒の種類
    let mut kinds = standard_kinds();
    let mut ids: HashSet<String> = kinds.iter().map(|k| k.id.clone()).collect();
    for c in &p.custom_pieces {
        if !ids.insert(c.id.clone()) {
            return Err(format!("特殊駒の id \"{}\" が重複、または標準駒と衝突しています", c.id));
        }
        kinds.push(convert_custom(c)?);
    }
    if kinds.len() > 64 {
        return Err("駒の種類が多すぎます（64種類まで）".into());
    }

    // 総枚数
    let mut inventory: Vec<u8> = (0..kinds.len())
        .map(|k| standard_inventory(k as KindId))
        .collect();
    for (id, &count) in &p.custom_inventory {
        let k = kind_index(&kinds, id)
            .filter(|&k| k as usize >= STANDARD_KIND_COUNT)
            .ok_or_else(|| format!("custom_inventory の \"{id}\" は未定義の特殊駒です"))?;
        if !(0..=40).contains(&count) {
            return Err(format!("\"{id}\" の総枚数 {count} は範囲外です（0～40）"));
        }
        inventory[k as usize] = count as u8;
    }
    for (id, &count) in &p.standard_inventory {
        let k = kind_index(&kinds, id)
            .filter(|&k| (k as usize) < STANDARD_KIND_COUNT && k != KING)
            .ok_or_else(|| format!("standard_inventory の \"{id}\" は一般駒（玉を除く）ではありません"))?;
        let max = standard_inventory(k) as i64;
        if !(0..=max).contains(&count) {
            return Err(format!(
                "{} の総枚数 {count} は範囲外です（0～{max}。一般駒は減らすことだけができます）",
                kinds[k as usize].name
            ));
        }
        inventory[k as usize] = count as u8;
    }

    let ctx = Ctx::new(
        kinds,
        inventory,
        Rules {
            attacker_king: r.attacker_king,
        },
    );
    let mut pos = Position::empty(&ctx, Side::Attacker);
    let mut used = vec![0i64; ctx.kind_count()];
    let mut kings = [0, 0];

    for item in &p.board {
        let sq = parse_square(item.square)?;
        if pos.board[sq as usize].is_some() {
            return Err(format!("{:?} に駒が重複しています", item.square));
        }
        let side = parse_side(&item.side)?;
        let kind = kind_index(&ctx.kinds, &item.piece)
            .ok_or_else(|| format!("盤上の駒 \"{}\" は未定義です", item.piece))?;
        let kd = &ctx.kinds[kind as usize];
        if item.promoted && !kd.can_promote() {
            return Err(format!("{:?} の {} は成れない駒です", item.square, kd.name));
        }
        if ctx.is_dead_square(kind, item.promoted, side, sq) {
            return Err(format!("{:?} の {} は行き所のない位置です", item.square, kd.name));
        }
        if kd.is_king {
            kings[side.idx()] += 1;
        } else {
            used[kind as usize] += 1;
        }
        pos.board[sq as usize] = Some(Piece {
            kind,
            promoted: item.promoted,
            side,
        });
    }
    if kings[Side::Defender.idx()] != 1 {
        return Err(format!("玉方の玉は1枚必要です（現在 {} 枚）", kings[1]));
    }
    let want_ak = if r.attacker_king { 1 } else { 0 };
    if kings[Side::Attacker.idx()] != want_ak {
        return Err(format!(
            "攻め方の玉の枚数が設定と一致しません（attacker_king={}、盤上 {} 枚）",
            r.attacker_king, kings[0]
        ));
    }
    // 二歩
    for side in [Side::Attacker, Side::Defender] {
        for f in 1..=9u8 {
            let n = (1..=9u8)
                .filter(|&rk| {
                    matches!(pos.board[make_sq(f, rk) as usize],
                        Some(pc) if pc.side == side && !pc.promoted && ctx.kinds[pc.kind as usize].is_pawn)
                })
                .count();
            if n > 1 {
                return Err(format!("{}筋に二歩があります（{}）", f, side_name(side)));
            }
        }
    }

    for (id, &count) in &p.attacker_hand {
        let kind = kind_index(&ctx.kinds, id)
            .ok_or_else(|| format!("持ち駒 \"{id}\" は未定義です"))?;
        if ctx.kinds[kind as usize].is_king || !ctx.kinds[kind as usize].can_drop {
            return Err(format!("\"{id}\" は持ち駒にできない駒です"));
        }
        if count < 0 {
            return Err(format!("持ち駒 \"{id}\" の枚数が負です"));
        }
        used[kind as usize] += count;
        pos.hands[Side::Attacker.idx()][kind as usize] = count as u8;
    }
    for k in 0..ctx.kind_count() {
        if ctx.kinds[k].is_king {
            continue;
        }
        let rem = ctx.inventory[k] as i64 - used[k];
        if rem < 0 {
            return Err(format!(
                "{} が総枚数 {} を超えています（使用 {} 枚）",
                ctx.kinds[k].name, ctx.inventory[k], used[k]
            ));
        }
        if ctx.kinds[k].can_drop {
            pos.hands[Side::Defender.idx()][k] = rem as u8;
        } else if rem > 0 {
            // 打てない駒は持ち駒として意味を持たないが、枚数は保持しておく。
            pos.hands[Side::Defender.idx()][k] = rem as u8;
        }
    }
    pos.refresh(&ctx);

    if pos.in_check(&ctx, Side::Defender) {
        return Err("攻め方の手番なのに玉方の玉に王手がかかっています（不正な局面）".into());
    }
    Ok(LoadedProblem { ctx, position: pos })
}

pub fn move_to_json(ctx: &Ctx, side: Side, m: Move) -> MoveJson {
    MoveJson {
        side: side_name(side).into(),
        kind: if m.from.is_some() { "move" } else { "drop" }.into(),
        piece: ctx.kinds[m.kind as usize].id.clone(),
        from: m.from.map(|s| [sq_file(s), sq_rank(s)]),
        to: [sq_file(m.to), sq_rank(m.to)],
        promote: m.promote,
    }
}

/// JSONの指し手を、現局面の詰将棋の手（攻め方は王手のみ）と照合して Move に直す。
pub fn move_from_json(ctx: &Ctx, pos: &mut Position, j: &MoveJson) -> Result<Move, String> {
    let side = parse_side(&j.side)?;
    if side != pos.side_to_move {
        return Err(format!("手番が違います：{j:?}"));
    }
    let kind = kind_index(&ctx.kinds, &j.piece)
        .ok_or_else(|| format!("駒 \"{}\" は未定義です", j.piece))?;
    let from = match (j.kind.as_str(), j.from) {
        ("move", Some(f)) => Some(parse_square(f)?),
        ("drop", None) => None,
        _ => return Err(format!("kind と from の組み合わせが不正です：{j:?}")),
    };
    let m = Move {
        from,
        to: parse_square(j.to)?,
        kind,
        promote: j.promote,
    };
    if pos.tsume_moves(ctx).contains(&m) {
        Ok(m)
    } else {
        Err(format!("合法な手ではありません：{j:?}"))
    }
}
