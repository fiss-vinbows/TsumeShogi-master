//! 駒の能力定義。
//!
//! 標準駒も特殊駒も同じ「能力データ」（MoveElem の並び）で表現し、
//! 合法手生成は能力データだけを見て動く。これにより、探索本体を書き換えずに
//! 利用者が作成した駒を追加できる（仕様 第5節・段階5の前提）。

/// 駒の種類の番号。PieceSet::kinds の添字。
pub type KindId = u8;

pub const KING: KindId = 0;
pub const ROOK: KindId = 1;
pub const BISHOP: KindId = 2;
pub const GOLD: KindId = 3;
pub const SILVER: KindId = 4;
pub const KNIGHT: KindId = 5;
pub const LANCE: KindId = 6;
pub const PAWN: KindId = 7;
/// 標準駒の種類数。特殊駒はこの番号から後ろに追加する。
pub const STANDARD_KIND_COUNT: usize = 8;

/// 手番・所属。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// 攻め方
    Attacker = 0,
    /// 玉方
    Defender = 1,
}

impl Side {
    #[inline]
    pub fn opp(self) -> Side {
        match self {
            Side::Attacker => Side::Defender,
            Side::Defender => Side::Attacker,
        }
    }
    #[inline]
    pub fn idx(self) -> usize {
        self as usize
    }
}

/// 移動の目的。quiet=空きマスへの移動、capture=敵駒の捕獲、both=両方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Quiet,
    Capture,
    Both,
}

impl Purpose {
    #[inline]
    pub fn quiet(self) -> bool {
        matches!(self, Purpose::Quiet | Purpose::Both)
    }
    #[inline]
    pub fn capture(self) -> bool {
        matches!(self, Purpose::Capture | Purpose::Both)
    }
}

/// 能力の1要素。複数要素は OR 条件（どれかを満たせば移動可能）。
/// 方向・オフセットは所有者から見た (右方向, 前方向)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoveElem {
    /// 着地点を指定する跳躍・1マス移動。経路上の駒は無視する。
    Leap { offsets: Vec<(i8, i8)>, purpose: Purpose },
    /// 直線移動。screens は出発点と到着点を除いた経路上の駒数（敵味方を問わない）。
    /// 砲の捕獲は screens=1、通常の飛び駒は screens=0。
    Ray {
        directions: Vec<(i8, i8)>,
        min_steps: u8,
        max_steps: Option<u8>,
        purpose: Purpose,
        screens: u8,
    },
}

/// 駒の種類の定義。
#[derive(Clone, Debug)]
pub struct KindDef {
    /// 内部識別子（例："rook"、"custom.queen"）。表示文字とは分離する。
    pub id: String,
    pub name: String,
    /// 盤上の表示文字（成っていない状態）。
    pub symbol: String,
    /// 成った状態の表示文字。成れない駒は None。
    pub promoted_symbol: Option<String>,
    pub movement: Vec<MoveElem>,
    /// 成った後の能力。成れない駒は None。
    pub promoted_movement: Option<Vec<MoveElem>>,
    /// 持ち駒から打てるか。
    pub can_drop: bool,
    /// 玉か。
    pub is_king: bool,
    /// 二歩・打歩詰めの対象となる「歩」か。
    pub is_pawn: bool,
}

impl KindDef {
    #[inline]
    pub fn can_promote(&self) -> bool {
        self.promoted_movement.is_some()
    }

    pub fn movement_of(&self, promoted: bool) -> &[MoveElem] {
        if promoted {
            self.promoted_movement.as_deref().unwrap_or(&self.movement)
        } else {
            &self.movement
        }
    }

    pub fn symbol_of(&self, promoted: bool) -> &str {
        if promoted {
            self.promoted_symbol.as_deref().unwrap_or(&self.symbol)
        } else {
            &self.symbol
        }
    }
}

const ORTH: [(i8, i8); 4] = [(0, 1), (0, -1), (1, 0), (-1, 0)];
const DIAG: [(i8, i8); 4] = [(1, 1), (-1, 1), (1, -1), (-1, -1)];
const GOLD_OFFSETS: [(i8, i8); 6] = [(0, 1), (1, 1), (-1, 1), (1, 0), (-1, 0), (0, -1)];

fn leap(offsets: &[(i8, i8)]) -> MoveElem {
    MoveElem::Leap {
        offsets: offsets.to_vec(),
        purpose: Purpose::Both,
    }
}

fn ray(directions: &[(i8, i8)]) -> MoveElem {
    MoveElem::Ray {
        directions: directions.to_vec(),
        min_steps: 1,
        max_steps: None,
        purpose: Purpose::Both,
        screens: 0,
    }
}

fn std_kind(
    id: &str,
    name: &str,
    symbol: &str,
    promoted_symbol: Option<&str>,
    movement: Vec<MoveElem>,
    promoted_movement: Option<Vec<MoveElem>>,
) -> KindDef {
    KindDef {
        id: id.to_string(),
        name: name.to_string(),
        symbol: symbol.to_string(),
        promoted_symbol: promoted_symbol.map(str::to_string),
        movement,
        promoted_movement,
        can_drop: id != "king",
        is_king: id == "king",
        is_pawn: id == "pawn",
    }
}

/// 標準駒8種の定義（番号は KING～PAWN の定数と一致させる）。
pub fn standard_kinds() -> Vec<KindDef> {
    let all8: Vec<(i8, i8)> = ORTH.iter().chain(DIAG.iter()).copied().collect();
    let gold = || vec![leap(&GOLD_OFFSETS)];
    vec![
        std_kind("king", "玉将", "玉", None, vec![leap(&all8)], None),
        std_kind(
            "rook",
            "飛車",
            "飛",
            Some("龍"),
            vec![ray(&ORTH)],
            Some(vec![ray(&ORTH), leap(&DIAG)]),
        ),
        std_kind(
            "bishop",
            "角行",
            "角",
            Some("馬"),
            vec![ray(&DIAG)],
            Some(vec![ray(&DIAG), leap(&ORTH)]),
        ),
        std_kind("gold", "金将", "金", None, gold(), None),
        std_kind(
            "silver",
            "銀将",
            "銀",
            Some("全"),
            vec![leap(&[(0, 1), (1, 1), (-1, 1), (1, -1), (-1, -1)])],
            Some(gold()),
        ),
        std_kind(
            "knight",
            "桂馬",
            "桂",
            Some("圭"),
            vec![leap(&[(1, 2), (-1, 2)])],
            Some(gold()),
        ),
        std_kind("lance", "香車", "香", Some("杏"), vec![ray(&[(0, 1)])], Some(gold())),
        std_kind("pawn", "歩兵", "歩", Some("と"), vec![leap(&[(0, 1)])], Some(gold())),
    ]
}

/// 標準駒の総枚数（玉を除く）。成駒は元の種類として数える。
pub fn standard_inventory(kind: KindId) -> u8 {
    match kind {
        ROOK | BISHOP => 2,
        GOLD | SILVER | KNIGHT | LANCE => 4,
        PAWN => 18,
        _ => 0,
    }
}
