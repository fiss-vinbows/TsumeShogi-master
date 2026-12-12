//! 局面・指し手・合法手生成（段階4の高速版）。
//!
//! 駒の能力データ（MoveElem）から、探索開始時に次の表を前計算して使う。
//! - 移動先の表：駒・所属・マスごとの跳躍先と直線の経路
//! - 利きの逆引き表：あるマスに利き得る跳躍元のマスと、直線の方向ごとの経路
//! 能力データだけから作るため、特殊駒・独自駒にもそのまま対応する。
//! 段階2の参照実装（refgen.rs、テスト専用）と合法手の集合が一致することをテストで確認する。
//!
//! 座標：筋 file=1..9、段 rank=1..9。マス番号 sq = (file-1)*9 + (rank-1)。
//! 攻め方は段の小さい方（1段目）へ進む。方向 (右, 前) は所有者基準で、
//! 攻め方では (筋の変化, 段の変化) = (-右, -前)、玉方では (+右, +前)。

use crate::piece::*;

pub const SQUARES: usize = 81;
pub type Square = u8;
/// 局面の同一性判定に使うハッシュ値（128ビットで衝突を実用上無視できる大きさにする）。
pub type Key = u128;

#[inline]
pub fn make_sq(file: u8, rank: u8) -> Square {
    (file - 1) * 9 + (rank - 1)
}
#[inline]
pub fn sq_file(sq: Square) -> u8 {
    sq / 9 + 1
}
#[inline]
pub fn sq_rank(sq: Square) -> u8 {
    sq % 9 + 1
}

/// 所有者基準の (右, 前) を盤上の (筋, 段) の変化に直す。
#[inline]
pub(crate) fn to_board_delta(side: Side, (right, fwd): (i8, i8)) -> (i8, i8) {
    match side {
        Side::Attacker => (-right, -fwd),
        Side::Defender => (right, fwd),
    }
}

#[inline]
pub(crate) fn offset_sq(sq: Square, df: i8, dr: i8) -> Option<Square> {
    let f = sq_file(sq) as i8 + df;
    let r = sq_rank(sq) as i8 + dr;
    if (1..=9).contains(&f) && (1..=9).contains(&r) {
        Some(make_sq(f as u8, r as u8))
    } else {
        None
    }
}

/// 成れる区域（攻め方は1～3段、玉方は7～9段）。
#[inline]
pub fn in_zone(side: Side, sq: Square) -> bool {
    let r = sq_rank(sq);
    match side {
        Side::Attacker => r <= 3,
        Side::Defender => r >= 7,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Piece {
    /// 成る前の種類。
    pub kind: KindId,
    pub promoted: bool,
    pub side: Side,
}

impl Piece {
    /// 能力の表を引くための番号（種類×2＋成り）。
    #[inline]
    pub fn code(self) -> usize {
        self.kind as usize * 2 + self.promoted as usize
    }
}

/// 指し手。from=None は駒打ち。捕獲した駒は局面から求める（自己申告に依存しない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Move {
    pub from: Option<Square>,
    pub to: Square,
    /// 動かす駒（打つ駒）の成る前の種類。
    pub kind: KindId,
    /// この手で成るか。
    pub promote: bool,
}

/// 取り消しに必要な情報。
#[derive(Clone, Copy, Debug)]
pub struct Undo {
    moved: Option<Piece>,
    captured: Option<Piece>,
    key: Key,
    hand_key: Key,
    king: [Option<Square>; 2],
}

/// 問題ごとに固定されるルール。
#[derive(Clone, Debug)]
pub struct Rules {
    pub attacker_king: bool,
}

/// 盤上の駒の移動先（前計算）。
enum GenElem {
    /// 跳躍先：(マス, 空きマスへ移動可, 捕獲可)
    Leap(Vec<(Square, bool, bool)>),
    /// 直線：出発点の隣から盤端までの経路
    Ray {
        path: Vec<Square>,
        /// 経路のマス集合と、マス番号が増える向きか（最初にぶつかる駒をビット演算で求める）
        mask: u128,
        inc: bool,
        min: u8,
        max: u8,
        screens: u8,
        quiet: bool,
        cap: bool,
    },
}

/// 直線の利きを持つ駒の条件。
#[derive(Clone, Copy)]
/// 玉以外の駒の手を指さずに合法と判定するための前計算（Position::pin_info）。
pub(crate) struct PinInfo {
    /// 自玉の位置
    king: Square,
    /// 自玉に王手をかけている駒の数
    checkers: u32,
    /// 王手を解消できるマス（王手の駒のマスと、直線の王手の間のマス）。王手の駒が1つのときだけ使う。
    evade: u128,
    /// ピンされた自分の駒のマス
    pub(crate) pinned: u128,
    /// ピンされた駒ごとの、動いてよいマス（玉とピンしている駒の間のマスと、ピンしている駒のマス）
    lines: [(Square, u128); 8],
    n_lines: usize,
}

impl PinInfo {
    /// 盤上の駒の手 m（玉の移動・駒打ちを除く）が合法か。判定できない手は None。
    #[inline]
    pub(crate) fn fast_legal(&self, m: Move) -> Option<bool> {
        let from = m.from?;
        if from == self.king {
            return None;
        }
        if self.checkers >= 2 {
            return Some(false); // 両王手は玉が動くしかない
        }
        let to = 1u128 << m.to;
        if self.checkers == 1 && self.evade & to == 0 {
            return Some(false);
        }
        if self.pinned & (1u128 << from) != 0 {
            let line = self.lines[..self.n_lines].iter().find(|l| l.0 == from).map_or(0, |l| l.1);
            return Some(line & to != 0);
        }
        Some(true)
    }
}

struct RayCap {
    code: u8,
    min: u8,
    max: u8,
    screens: u8,
}

/// 盤上の方向ごとの直線の利き（攻撃側の所属ごと）。
struct RayDir {
    caps: Vec<RayCap>,
    max_screens: u8,
}

/// 駒定義・枚数・ルールと、そこから前計算した表をまとめた探索の文脈。
/// 探索開始時に固定し、探索中は変更しない（仕様 第14節の「固定した状態で探索」）。
pub struct Ctx {
    pub kinds: Vec<KindDef>,
    /// 種類ごとの総枚数（盤上＋双方の持ち駒）。玉は0として扱う。
    pub inventory: Vec<u8>,
    pub rules: Rules,
    zob_board: Vec<Key>,
    zob_hand: Vec<Key>,
    zob_side: Key,
    hand_slots: usize,
    /// 行き所のないマスの表：[((kind*2+promoted)*2+side)*81+sq]
    dead: Vec<bool>,
    /// 移動先：[(code*2+side)*81+sq]
    gen: Vec<Vec<GenElem>>,
    /// マスごとの周り8マスの集合（玉の逃げ道の数の計算用）
    king_ring: Vec<u128>,
    /// 利きの逆引き（跳躍）：[side*81+target] → (攻撃元のマス, 利き得る駒番号の集合)
    attack_leaps: Vec<Vec<(Square, u128)>>,
    /// 利きの逆引き（直線）：[side*81+target] → (方向番号, 攻撃元へ向かう経路)
    /// （方向番号, 経路, 経路のマス集合, マス番号が増える向きか）
    attack_rays: Vec<Vec<(u16, Vec<Square>, u128, bool)>>,
    /// 方向番号 → 条件：[side][dir]
    ray_dirs: [Vec<RayDir>; 2],
    /// 経路上の駒を必要とする直線（砲など）を持つ駒があるか。
    has_screens: bool,
    /// 問題に使う駒が標準駒だけか（特殊駒の枚数がすべて0）。標準駒専用の判定に使う。
    std_only: bool,
    /// 玉の種類番号。
    pub king_kind: Option<KindId>,
}

/// 固定シードの擬似乱数（再現性のため）。
struct SplitMix64(u64);
impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn next128(&mut self) -> Key {
        ((self.next() as u128) << 64) | self.next() as u128
    }
}

const NO_MAX: u8 = u8::MAX;

impl Ctx {
    pub fn new(kinds: Vec<KindDef>, inventory: Vec<u8>, rules: Rules) -> Ctx {
        let nk = kinds.len();
        assert!(nk <= 64, "駒の種類は64種類まで");
        let mut rng = SplitMix64(0x5453_554D_4531);
        let zob_board = (0..SQUARES * 2 * nk * 2).map(|_| rng.next128()).collect();
        let hand_slots = inventory.iter().copied().max().unwrap_or(0) as usize + 1;
        let zob_hand = (0..2 * nk * hand_slots)
            .map(|i| if i % hand_slots == 0 { 0 } else { rng.next128() })
            .collect();
        let zob_side = rng.next128();
        let king_kind = kinds.iter().position(|k| k.is_king).map(|i| i as KindId);
        let mut ctx = Ctx {
            kinds,
            inventory,
            rules,
            zob_board,
            zob_hand,
            zob_side,
            hand_slots,
            dead: Vec::new(),
            gen: Vec::new(),
            king_ring: (0..SQUARES as Square)
                .map(|sq| {
                    let (f, r) = (sq_file(sq) as i8, sq_rank(sq) as i8);
                    let mut m = 0u128;
                    for df in -1i8..=1 {
                        for dr in -1i8..=1 {
                            let (nf, nr) = (f + df, r + dr);
                            if (df, dr) != (0, 0) && (1..=9).contains(&nf) && (1..=9).contains(&nr) {
                                m |= 1u128 << make_sq(nf as u8, nr as u8);
                            }
                        }
                    }
                    m
                })
                .collect(),
            attack_leaps: Vec::new(),
            attack_rays: Vec::new(),
            ray_dirs: [Vec::new(), Vec::new()],
            has_screens: false,
            std_only: false,
            king_kind,
        };
        ctx.std_only = (crate::piece::STANDARD_KIND_COUNT..ctx.kinds.len()).all(|k| ctx.inventory.get(k).map_or(true, |&n| n == 0));
        ctx.dead = ctx.build_dead_table();
        ctx.build_tables();
        ctx
    }

    #[inline]
    pub fn kind_count(&self) -> usize {
        self.kinds.len()
    }

    #[inline]
    fn zb(&self, sq: Square, p: Piece) -> Key {
        let nk = self.kinds.len();
        self.zob_board[((sq as usize * 2 + p.side.idx()) * nk + p.kind as usize) * 2 + p.promoted as usize]
    }

    #[inline]
    fn zh(&self, side: Side, kind: KindId, count: u8) -> Key {
        let c = count as usize;
        if c >= self.hand_slots {
            // 枚数検査済みの問題では起きない。念のため異なる値を返す。
            return (c as u128).wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C834);
        }
        self.zob_hand[(side.idx() * self.kinds.len() + kind as usize) * self.hand_slots + c]
    }

    /// 行き所のないマスか。所有者の向きと能力に照らして、どのような駒配置でも
    /// 移動・捕獲先を持ち得ない場合に true（一時的に塞がれているだけの場合は false）。
    #[inline]
    pub fn is_dead_square(&self, kind: KindId, promoted: bool, side: Side, sq: Square) -> bool {
        self.dead[((kind as usize * 2 + promoted as usize) * 2 + side.idx()) * SQUARES + sq as usize]
    }

    fn build_dead_table(&self) -> Vec<bool> {
        let nk = self.kinds.len();
        let mut t = vec![false; nk * 2 * 2 * SQUARES];
        for k in 0..nk {
            for prom in [false, true] {
                let elems = self.kinds[k].movement_of(prom);
                for side in [Side::Attacker, Side::Defender] {
                    for sq in 0..SQUARES as Square {
                        let any = elems.iter().any(|e| elem_has_destination(e, side, sq));
                        t[((k * 2 + prom as usize) * 2 + side.idx()) * SQUARES + sq as usize] = !any;
                    }
                }
            }
        }
        t
    }

    fn build_tables(&mut self) {
        let nk = self.kinds.len();
        let mut gen: Vec<Vec<GenElem>> = (0..nk * 2 * 2 * SQUARES).map(|_| Vec::new()).collect();
        // 跳躍の利き：[side] → 盤上の差分 (df,dr)（攻撃元→標的）ごとの駒番号集合
        let mut leap_deltas: [Vec<((i8, i8), u128)>; 2] = [Vec::new(), Vec::new()];
        let mut ray_deltas: [Vec<(i8, i8)>; 2] = [Vec::new(), Vec::new()];
        let mut ray_dirs: [Vec<RayDir>; 2] = [Vec::new(), Vec::new()];
        let mut has_screens = false;

        for k in 0..nk {
            let promos: &[bool] = if self.kinds[k].can_promote() { &[false, true] } else { &[false] };
            for &prom in promos {
                let code = k * 2 + prom as usize;
                for side in [Side::Attacker, Side::Defender] {
                    let si = side.idx();
                    for e in self.kinds[k].movement_of(prom) {
                        match e {
                            MoveElem::Leap { offsets, purpose } => {
                                for &o in offsets {
                                    let d = to_board_delta(side, o);
                                    if purpose.capture() {
                                        match leap_deltas[si].iter_mut().find(|(dd, _)| *dd == d) {
                                            Some((_, m)) => *m |= 1u128 << code,
                                            None => leap_deltas[si].push((d, 1u128 << code)),
                                        }
                                    }
                                }
                                for sq in 0..SQUARES as Square {
                                    let t: Vec<(Square, bool, bool)> = offsets
                                        .iter()
                                        .filter_map(|&o| {
                                            let (df, dr) = to_board_delta(side, o);
                                            offset_sq(sq, df, dr)
                                        })
                                        .map(|to| (to, purpose.quiet(), purpose.capture()))
                                        .collect();
                                    if !t.is_empty() {
                                        gen[(code * 2 + si) * SQUARES + sq as usize].push(GenElem::Leap(t));
                                    }
                                }
                            }
                            MoveElem::Ray {
                                directions,
                                min_steps,
                                max_steps,
                                purpose,
                                screens,
                            } => {
                                // 経路上の駒を必要とする直線（砲など）を持つ駒が問題に1枚以上あるときだけ、
                                // 標準駒向けの高速化を止める（枚数0の駒は盤上にも持ち駒にも現れない）
                                if *screens > 0 && self.inventory.get(k).map_or(true, |&n| n > 0) {
                                    has_screens = true;
                                }
                                let max = max_steps.unwrap_or(NO_MAX);
                                for &o in directions {
                                    let d = to_board_delta(side, o);
                                    if purpose.capture() {
                                        let di = match ray_deltas[si].iter().position(|&x| x == d) {
                                            Some(i) => i,
                                            None => {
                                                ray_deltas[si].push(d);
                                                ray_dirs[si].push(RayDir { caps: Vec::new(), max_screens: 0 });
                                                ray_deltas[si].len() - 1
                                            }
                                        };
                                        let rd = &mut ray_dirs[si][di];
                                        rd.caps.push(RayCap { code: code as u8, min: *min_steps, max, screens: *screens });
                                        rd.max_screens = rd.max_screens.max(*screens);
                                    }
                                    for sq in 0..SQUARES as Square {
                                        let mut path = Vec::new();
                                        let mut s = sq;
                                        while let Some(n) = offset_sq(s, d.0, d.1) {
                                            path.push(n);
                                            s = n;
                                            if path.len() >= max as usize {
                                                break;
                                            }
                                        }
                                        if !path.is_empty() {
                                            let mask = path_mask(&path);
                                            let inc = path[0] > sq;
                                            gen[(code * 2 + si) * SQUARES + sq as usize].push(GenElem::Ray {
                                                path,
                                                mask,
                                                inc,
                                                min: *min_steps,
                                                max,
                                                screens: *screens,
                                                quiet: purpose.quiet(),
                                                cap: purpose.capture(),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 逆引き表
        let mut attack_leaps = Vec::with_capacity(2 * SQUARES);
        let mut attack_rays = Vec::with_capacity(2 * SQUARES);
        for si in 0..2 {
            for t in 0..SQUARES as Square {
                let mut ls = Vec::new();
                for &((df, dr), mask) in &leap_deltas[si] {
                    if let Some(src) = offset_sq(t, -df, -dr) {
                        ls.push((src, mask));
                    }
                }
                attack_leaps.push(ls);
                let mut rs = Vec::new();
                for (di, &(df, dr)) in ray_deltas[si].iter().enumerate() {
                    let mut path = Vec::new();
                    let mut s = t;
                    while let Some(n) = offset_sq(s, -df, -dr) {
                        path.push(n);
                        s = n;
                    }
                    if !path.is_empty() {
                        let mask = path_mask(&path);
                        let inc = path[0] > t;
                        rs.push((di as u16, path, mask, inc));
                    }
                }
                attack_rays.push(rs);
            }
        }
        self.gen = gen;
        self.attack_leaps = attack_leaps;
        self.attack_rays = attack_rays;
        self.ray_dirs = ray_dirs;
        self.has_screens = has_screens;
    }
}

/// 経路のマス集合。
fn path_mask(path: &[Square]) -> u128 {
    path.iter().fold(0u128, |m, &s| m | 1u128 << s)
}

/// 経路（マス集合 mask、マス番号が増える向きなら inc）の上で、occ の中で最初にぶつかるマス。
/// 直線の経路は1歩ごとにマス番号が一定の差で変わるので、増える向きなら最下位、減る向きなら最上位のビット。
#[inline]
fn first_on_path(mask: u128, occ: u128, inc: bool) -> Option<Square> {
    let x = mask & occ;
    if x == 0 {
        None
    } else if inc {
        Some(x.trailing_zeros() as Square)
    } else {
        Some(127 - x.leading_zeros() as Square)
    }
}

/// 経路の上で、マス b より手前（出発点側）のマスの集合。
#[inline]
fn before_on_path(mask: u128, b: Square, inc: bool) -> u128 {
    if inc {
        mask & ((1u128 << b) - 1)
    } else {
        mask & !((1u128 << b) | ((1u128 << b) - 1))
    }
}

/// 能力要素が、ある駒配置のもとで盤内の移動先を持ち得るか。
fn elem_has_destination(e: &MoveElem, side: Side, sq: Square) -> bool {
    match e {
        MoveElem::Leap { offsets, .. } => offsets.iter().any(|&o| {
            let (df, dr) = to_board_delta(side, o);
            offset_sq(sq, df, dr).is_some()
        }),
        MoveElem::Ray {
            directions,
            min_steps,
            max_steps,
            screens,
            ..
        } => {
            // 経路上に screens 枚を置いた次のマスが最も近い到着点。
            let need = (*min_steps).max(*screens + 1).max(1);
            if let Some(m) = max_steps {
                if need > *m {
                    return false;
                }
            }
            directions.iter().any(|&d| {
                let (df, dr) = to_board_delta(side, d);
                offset_sq(sq, df * need as i8, dr * need as i8).is_some()
            })
        }
    }
}

#[derive(Clone, Debug)]
pub struct Position {
    pub board: [Option<Piece>; SQUARES],
    /// 持ち駒 [手番][種類] の枚数。
    pub hands: [Vec<u8>; 2],
    pub side_to_move: Side,
    /// 局面全体（盤面・双方の持ち駒・手番）の鍵。千日手・循環の判定に使う。
    pub key: Key,
    /// 持ち駒部分の鍵。key ^ hand_key が盤面と手番だけの鍵になる。
    pub hand_key: Key,
    /// 玉の位置のキャッシュ [手番]。
    king: [Option<Square>; 2],
    /// 盤上の駒があるマスの集合（board と常に一致させる）。
    occ: u128,
}

impl PartialEq for Position {
    fn eq(&self, o: &Self) -> bool {
        self.board == o.board && self.hands == o.hands && self.side_to_move == o.side_to_move
    }
}
impl Eq for Position {}

impl Position {
    /// 空の局面を作る。駒は board / hands に置いた後、refresh で鍵と玉の位置を確定する。
    pub fn empty(ctx: &Ctx, side_to_move: Side) -> Position {
        let nk = ctx.kind_count();
        let mut p = Position {
            board: [None; SQUARES],
            hands: [vec![0; nk], vec![0; nk]],
            side_to_move,
            key: 0,
            hand_key: 0,
            king: [None, None],
            occ: 0,
        };
        p.refresh(ctx);
        p
    }

    /// 盤面・持ち駒を直接書き換えた後に、鍵と玉の位置を計算し直す。
    pub fn refresh(&mut self, ctx: &Ctx) {
        self.occ = (0..SQUARES).filter(|&i| self.board[i].is_some()).fold(0u128, |m, i| m | 1u128 << i);
        self.key = self.compute_key(ctx);
        self.hand_key = self.compute_hand_key(ctx);
        for side in [Side::Attacker, Side::Defender] {
            self.king[side.idx()] = self.board.iter().position(|p| {
                matches!(p, Some(p) if p.side == side && ctx.kinds[p.kind as usize].is_king)
            }).map(|i| i as Square);
        }
    }

    fn compute_hand_key(&self, ctx: &Ctx) -> Key {
        let mut k: Key = 0;
        for side in [Side::Attacker, Side::Defender] {
            for (kind, &c) in self.hands[side.idx()].iter().enumerate() {
                k ^= ctx.zh(side, kind as KindId, c);
            }
        }
        k
    }

    /// 鍵を一から計算する（差分更新の検査にも使う）。
    pub fn compute_key(&self, ctx: &Ctx) -> Key {
        let mut k: Key = 0;
        for (sq, p) in self.board.iter().enumerate() {
            if let Some(p) = p {
                k ^= ctx.zb(sq as Square, *p);
            }
        }
        k ^= self.compute_hand_key(ctx);
        if self.side_to_move == Side::Defender {
            k ^= ctx.zob_side;
        }
        k
    }

    /// 盤面と手番だけの鍵（持ち駒を除く）。持ち駒の優越関係を使う局面表の索引に使う。
    #[inline]
    pub fn board_key(&self) -> Key {
        self.key ^ self.hand_key
    }

    #[inline]
    pub fn king_sq(&self, _ctx: &Ctx, side: Side) -> Option<Square> {
        self.king[side.idx()]
    }

    pub fn do_move(&mut self, ctx: &Ctx, m: Move) -> Undo {
        let side = self.side_to_move;
        let undo = Undo {
            moved: None,
            captured: None,
            key: self.key,
            hand_key: self.hand_key,
            king: self.king,
        };
        let mut moved = None;
        let mut captured = None;
        match m.from {
            Some(from) => {
                let piece = self.board[from as usize].take().expect("移動元に駒がありません");
                self.occ = (self.occ & !(1u128 << from)) | 1u128 << m.to;
                self.key ^= ctx.zb(from, piece);
                moved = Some(piece);
                if let Some(c) = self.board[m.to as usize] {
                    self.key ^= ctx.zb(m.to, c);
                    captured = Some(c);
                    let h = &mut self.hands[side.idx()][c.kind as usize];
                    let d = ctx.zh(side, c.kind, *h) ^ ctx.zh(side, c.kind, *h + 1);
                    self.key ^= d;
                    self.hand_key ^= d;
                    *h += 1;
                }
                let np = Piece {
                    kind: piece.kind,
                    promoted: piece.promoted || m.promote,
                    side,
                };
                self.board[m.to as usize] = Some(np);
                self.key ^= ctx.zb(m.to, np);
                if Some(piece.kind) == ctx.king_kind {
                    self.king[side.idx()] = Some(m.to);
                }
            }
            None => {
                let h = &mut self.hands[side.idx()][m.kind as usize];
                debug_assert!(*h > 0);
                let d = ctx.zh(side, m.kind, *h) ^ ctx.zh(side, m.kind, *h - 1);
                self.key ^= d;
                self.hand_key ^= d;
                *h -= 1;
                let np = Piece {
                    kind: m.kind,
                    promoted: false,
                    side,
                };
                self.board[m.to as usize] = Some(np);
                self.occ |= 1u128 << m.to;
                self.key ^= ctx.zb(m.to, np);
            }
        }
        self.side_to_move = side.opp();
        self.key ^= ctx.zob_side;
        Undo { moved, captured, ..undo }
    }

    pub fn undo_move(&mut self, m: Move, u: Undo) {
        let side = self.side_to_move.opp();
        self.side_to_move = side;
        match m.from {
            Some(from) => {
                self.board[from as usize] = u.moved;
                self.board[m.to as usize] = u.captured;
                self.occ |= 1u128 << from;
                if u.captured.is_none() {
                    self.occ &= !(1u128 << m.to);
                }
                if let Some(c) = u.captured {
                    self.hands[side.idx()][c.kind as usize] -= 1;
                }
            }
            None => {
                self.board[m.to as usize] = None;
                self.occ &= !(1u128 << m.to);
                self.hands[side.idx()][m.kind as usize] += 1;
            }
        }
        self.key = u.key;
        self.hand_key = u.hand_key;
        self.king = u.king;
    }

    /// side の駒が sq を攻撃しているか（そのマスの敵駒を取れるか）。
    pub fn is_attacked(&self, ctx: &Ctx, sq: Square, by: Side) -> bool {
        self.scan_attacks(ctx, sq, by, true).0 > 0
    }

    /// sq への by 側の利きを調べる。返り値：(利いている駒の数, 合駒で防げるマスの集合)。
    /// 合駒で防げるマスは、すべての利きについて「間に駒を置けば利きが消える」マスの共通部分。
    /// first_only=true なら最初の利きを見つけた時点で打ち切る（集合は不正確）。
    fn scan_attacks(&self, ctx: &Ctx, sq: Square, by: Side, first_only: bool) -> (u32, u128) {
        let si = by.idx();
        let mut count = 0;
        let mut block: u128 = !0;
        for &(src, mask) in &ctx.attack_leaps[si * SQUARES + sq as usize] {
            if let Some(p) = self.board[src as usize] {
                if p.side == by && (mask >> p.code()) & 1 != 0 {
                    count += 1;
                    block = 0; // 跳躍の利きは合駒で防げない
                    if first_only {
                        return (count, block);
                    }
                }
            }
        }
        for (di, path, mask, inc) in &ctx.attack_rays[si * SQUARES + sq as usize] {
            let rd = &ctx.ray_dirs[si][*di as usize];
            if rd.max_screens == 0 {
                // 最初にぶつかる駒が、その距離でこの方向に利く駒か
                if let Some(b) = first_on_path(*mask, self.occ, *inc) {
                    let p = self.board[b as usize].expect("占有ビットボードと盤面が不一致");
                    if p.side == by {
                        // 距離（何マス目か）：1歩ごとのマス番号の差で割る
                        let step = (path[0] as i32 - sq as i32).abs();
                        let k = ((b as i32 - sq as i32).abs() / step) as u8;
                        let code = p.code() as u8;
                        if rd.caps.iter().any(|c| c.code == code && k >= c.min && k <= c.max) {
                            count += 1;
                            block &= before_on_path(*mask, b, *inc);
                            if first_only {
                                return (count, block);
                            }
                        }
                    }
                }
                continue;
            }
            let mut cnt = 0u8;
            let mut between: u128 = 0;
            for (i, &s) in path.iter().enumerate() {
                let k = (i + 1) as u8;
                let here = if self.occ & (1u128 << s) == 0 { None } else { self.board[s as usize] };
                match here {
                    None => between |= 1u128 << s,
                    Some(p) => {
                        if p.side == by {
                            let code = p.code() as u8;
                            if rd.caps.iter().any(|c| {
                                c.code == code && c.screens == cnt && k >= c.min && k <= c.max
                            }) {
                                count += 1;
                                block &= between;
                                if first_only {
                                    return (count, block);
                                }
                            }
                        }
                        cnt += 1;
                        if cnt > rd.max_screens {
                            break;
                        }
                    }
                }
            }
        }
        (count, if count == 0 { 0 } else { block })
    }

    /// 手番側の玉への王手を合駒で防げるマスの集合（王手でなければ 0）。
    pub fn check_block_mask(&self, ctx: &Ctx) -> u128 {
        let side = self.side_to_move;
        match self.king[side.idx()] {
            Some(k) => self.scan_attacks(ctx, k, side.opp(), false).1,
            None => 0,
        }
    }

    #[inline]
    pub fn in_check(&self, ctx: &Ctx, side: Side) -> bool {
        match self.king[side.idx()] {
            Some(k) => self.is_attacked(ctx, k, side.opp()),
            None => false,
        }
    }

    /// 盤上の駒 p（from にある）の移動先を out に追加する（成り・不成の展開込み）。
    fn push_piece_moves(&self, ctx: &Ctx, from: Square, p: Piece, out: &mut Vec<Move>) {
        let side = p.side;
        let mut seen: u128 = 0;
        for e in &ctx.gen[(p.code() * 2 + side.idx()) * SQUARES + from as usize] {
            match e {
                GenElem::Leap(ts) => {
                    for &(to, quiet, cap) in ts {
                        match self.board[to as usize] {
                            None if quiet => seen |= 1u128 << to,
                            Some(q) if cap && q.side != side => seen |= 1u128 << to,
                            _ => {}
                        }
                    }
                }
                GenElem::Ray {
                    path,
                    mask,
                    inc,
                    min,
                    max,
                    screens,
                    quiet,
                    cap,
                } => {
                    if *screens == 0 && *min <= 1 {
                        // 経路は max までに切ってある。最初にぶつかる駒の手前は空きマス、その駒は取れるか。
                        match first_on_path(*mask, self.occ, *inc) {
                            Some(b) => {
                                if *quiet {
                                    seen |= before_on_path(*mask, b, *inc);
                                }
                                if *cap && self.board[b as usize].map_or(false, |q| q.side != side) {
                                    seen |= 1u128 << b;
                                }
                            }
                            None => {
                                if *quiet {
                                    seen |= *mask;
                                }
                            }
                        }
                        continue;
                    }
                    let mut cnt = 0u8;
                    for (i, &s) in path.iter().enumerate() {
                        let k = (i + 1) as u8;
                        if k > *max {
                            break;
                        }
                        let occ = self.board[s as usize];
                        if cnt == *screens && k >= *min {
                            match occ {
                                None if *quiet => seen |= 1u128 << s,
                                Some(q) if *cap && q.side != side => seen |= 1u128 << s,
                                _ => {}
                            }
                        }
                        if occ.is_some() {
                            cnt += 1;
                            if cnt > *screens {
                                break;
                            }
                        }
                    }
                }
            }
        }
        let kd = &ctx.kinds[p.kind as usize];
        let can_prom = !p.promoted && kd.can_promote();
        while seen != 0 {
            let to = seen.trailing_zeros() as Square;
            seen &= seen - 1;
            let base = Move {
                from: Some(from),
                to,
                kind: p.kind,
                promote: false,
            };
            if can_prom && (in_zone(side, from) || in_zone(side, to)) {
                out.push(Move { promote: true, ..base });
            }
            if !ctx.is_dead_square(p.kind, p.promoted, side, to) {
                out.push(base);
            }
        }
    }

    /// 開き王手になり得る side の駒：玉 king から見て最初の駒が side の駒で、その後ろの最初の駒が
    /// side の直線の駒（その距離で玉に利く）であるもの。返り値は（駒のマス, その直線のマス集合）。
    /// 砲など経路上の駒を必要とする直線は扱わない（呼び出し側で除く）。
    fn discoverers(&self, ctx: &Ctx, side: Side, king: Square) -> Vec<(Square, u128)> {
        let si = side.idx();
        let mut out = Vec::new();
        for (di, path, mask, inc) in &ctx.attack_rays[si * SQUARES + king as usize] {
            let b1 = match first_on_path(*mask, self.occ, *inc) {
                Some(b) => b,
                None => continue,
            };
            if !matches!(self.board[b1 as usize], Some(p) if p.side == side) {
                continue;
            }
            let beyond = *mask & !before_on_path(*mask, b1, *inc) & !(1u128 << b1);
            let b2 = match first_on_path(beyond, self.occ, *inc) {
                Some(b) => b,
                None => continue,
            };
            let p2 = match self.board[b2 as usize] {
                Some(p) if p.side == side => p,
                _ => continue,
            };
            let step = (path[0] as i32 - king as i32).abs();
            let k = ((b2 as i32 - king as i32).abs() / step) as u8;
            let code = p2.code() as u8;
            let rd = &ctx.ray_dirs[si][*di as usize];
            if rd.caps.iter().any(|c| c.code == code && c.screens == 0 && k >= c.min && k <= c.max) {
                out.push((b1, *mask));
            }
        }
        out
    }

    /// 玉 king から side の直線の利きの方向に伸ばした線上のマスの集合（盤上の駒に関係なく端まで）。
    fn king_lines(&self, ctx: &Ctx, side: Side, king: Square) -> u128 {
        let mut m: u128 = 0;
        for (_, path, _, _) in &ctx.attack_rays[side.idx() * SQUARES + king as usize] {
            for &sq in path {
                m |= 1u128 << sq;
            }
        }
        m
    }

    /// 能力の番号 code（種類×2＋成り）の side の駒が、そのマスに来れば玉 king に直接利くマスの集合。
    /// 直線は、玉から数えて間の駒がちょうど必要な枚数（砲なら1枚）になる範囲のマス
    /// （その範囲の終わりの駒のマスも含む＝取って利く）。
    fn direct_check_mask(&self, ctx: &Ctx, code: usize, side: Side, king: Square) -> u128 {
        let si = side.idx();
        let mut mask: u128 = 0;
        for &(src, m) in &ctx.attack_leaps[si * SQUARES + king as usize] {
            if (m >> code) & 1 != 0 {
                mask |= 1u128 << src;
            }
        }
        for (di, path, _, _) in &ctx.attack_rays[si * SQUARES + king as usize] {
            let rd = &ctx.ray_dirs[si][*di as usize];
            for cap in rd.caps.iter().filter(|c| c.code as usize == code) {
                let mut cnt = 0u8;
                for (i, &sq) in path.iter().enumerate() {
                    let k = (i + 1) as u8;
                    if k > cap.max {
                        break;
                    }
                    if cnt == cap.screens && k >= cap.min {
                        mask |= 1u128 << sq;
                    }
                    if self.board[sq as usize].is_some() {
                        cnt += 1;
                        if cnt > cap.screens {
                            break;
                        }
                    }
                }
            }
        }
        mask
    }

    /// 玉 king に、side の kind（成る前）を打てば直接利くマスの集合（空きマスのみ）。
    /// 利きの逆引き表を使う。経路上の駒を必要とする直線（砲など）は扱わない。
    fn drop_check_mask(&self, ctx: &Ctx, kind: KindId, side: Side, king: Square) -> u128 {
        let code = kind as usize * 2;
        let si = side.idx();
        let mut mask: u128 = 0;
        for &(src, m) in &ctx.attack_leaps[si * SQUARES + king as usize] {
            if (m >> code) & 1 != 0 && self.board[src as usize].is_none() {
                mask |= 1u128 << src;
            }
        }
        for (di, path, _, _) in &ctx.attack_rays[si * SQUARES + king as usize] {
            let rd = &ctx.ray_dirs[si][*di as usize];
            for cap in rd.caps.iter().filter(|c| c.code as usize == code && c.screens == 0) {
                for (i, &sq) in path.iter().enumerate() {
                    if self.board[sq as usize].is_some() {
                        break;
                    }
                    let k = (i + 1) as u8;
                    if k > cap.max {
                        break;
                    }
                    if k >= cap.min {
                        mask |= 1u128 << sq;
                    }
                }
            }
        }
        mask
    }

    /// kind の駒打ちを targets のマスへ追加する（行き所なし・二歩を除く）。
    fn push_drops_kind(&self, ctx: &Ctx, kind: KindId, targets: u128, out: &mut Vec<Move>) {
        let side = self.side_to_move;
        let pawn = ctx.kinds[kind as usize].is_pawn;
        let pawn_files = if pawn { self.unpromoted_pawn_files(ctx, side) } else { 0 };
        let mut t = targets;
        while t != 0 {
            let to = t.trailing_zeros() as Square;
            t &= t - 1;
            if self.board[to as usize].is_some()
                || ctx.is_dead_square(kind, false, side, to)
                || (pawn && pawn_files & (1 << sq_file(to)) != 0)
            {
                continue;
            }
            out.push(Move { from: None, to, kind, promote: false });
        }
    }

    /// 駒打ちを out に追加する。targets は打つ候補のマスの集合。
    fn push_drops(&self, ctx: &Ctx, targets: u128, out: &mut Vec<Move>) {
        let side = self.side_to_move;
        for kind in 0..ctx.kind_count() {
            if self.hands[side.idx()][kind] == 0 || !ctx.kinds[kind].can_drop {
                continue;
            }
            let kind = kind as KindId;
            let pawn = ctx.kinds[kind as usize].is_pawn;
            // 二歩：成っていない歩のある筋
            let pawn_files = if pawn { self.unpromoted_pawn_files(ctx, side) } else { 0 };
            let mut t = targets;
            while t != 0 {
                let to = t.trailing_zeros() as Square;
                t &= t - 1;
                if self.board[to as usize].is_some()
                    || ctx.is_dead_square(kind, false, side, to)
                    || (pawn && pawn_files & (1 << sq_file(to)) != 0)
                {
                    continue;
                }
                out.push(Move {
                    from: None,
                    to,
                    kind,
                    promote: false,
                });
            }
        }
    }

    /// from にある手番側の駒の疑似合法手（成・不成の展開込み、自玉の安全は未検査）。
    pub fn moves_from(&self, ctx: &Ctx, from: Square) -> Vec<Move> {
        let mut out = Vec::new();
        if let Some(p) = self.board[from as usize] {
            if p.side == self.side_to_move {
                self.push_piece_moves(ctx, from, p, &mut out);
            }
        }
        out
    }

    /// 玉方の玉から見て、マス s の向こう側（同じ向きの一直線上）で最初に出会う駒のマス。
    pub fn first_piece_beyond(&self, ctx: &Ctx, s: Square) -> Option<Square> {
        let k = self.king[Side::Defender.idx()]?;
        let _ = ctx;
        let (df, dr) = (sq_file(s) as i8 - sq_file(k) as i8, sq_rank(s) as i8 - sq_rank(k) as i8);
        // 縦・横・斜めの一直線上でなければ対象外
        if !(df == 0 || dr == 0 || df.abs() == dr.abs()) {
            return None;
        }
        let (uf, ur) = (df.signum(), dr.signum());
        let mut cur = s;
        while let Some(n) = offset_sq(cur, uf, ur) {
            if self.board[n as usize].is_some() {
                return Some(n);
            }
            cur = n;
        }
        None
    }

    /// 手番側の疑似合法手（自玉の安全・打歩詰めは未検査）。
    pub fn pseudo_moves(&self, ctx: &Ctx) -> Vec<Move> {
        let side = self.side_to_move;
        let mut out = Vec::with_capacity(128);
        // 駒のあるマスだけを、マス番号の小さい順に見る
        let mut occ = self.occ;
        while occ != 0 {
            let from = occ.trailing_zeros() as Square;
            occ &= occ - 1;
            if let Some(p) = self.board[from as usize] {
                if p.side == side {
                    self.push_piece_moves(ctx, from, p, &mut out);
                }
            }
        }
        self.push_drops(ctx, ALL_SQUARES, &mut out);
        out
    }

    /// side の成っていない歩がある筋の集合（ビット f が筋 f）。二歩の判定用。
    /// 盤の全マスではなく、駒のあるマスだけを見る（2026-12-01、以前は筋ごとに9マスずつ見ていた）。
    fn unpromoted_pawn_files(&self, ctx: &Ctx, side: Side) -> u16 {
        let mut files = 0u16;
        let mut occ = self.occ;
        while occ != 0 {
            let sq = occ.trailing_zeros() as Square;
            occ &= occ - 1;
            if let Some(p) = self.board[sq as usize] {
                if p.side == side && !p.promoted && ctx.kinds[p.kind as usize].is_pawn {
                    files |= 1 << sq_file(sq);
                }
            }
        }
        files
    }

    /// 手番側の合法手。自玉を王手にさらす手・打歩詰めを除く。
    pub fn legal_moves(&mut self, ctx: &Ctx) -> Vec<Move> {
        let side = self.side_to_move;
        let cands = self.candidate_moves(ctx);
        // 王手をかけている駒が1つで、経路上の駒を必要とする直線（砲など）も相手の玉もなければ、
        // 合駒で防げるマスへの駒打ちは必ず王手を解消し、相手に王手をかけることもない
        // （候補の駒打ちは candidate_moves が防げるマスだけに絞っている）。
        let drops_ok = !ctx.has_screens
            && self.king[side.opp().idx()].is_none()
            && match self.king[side.idx()] {
                Some(k) => self.scan_attacks(ctx, k, side.opp(), false).0 == 1,
                None => false,
            };
        let pins = self.pin_info(ctx, side);
        cands
            .into_iter()
            .filter(|&m| {
                (drops_ok && m.from.is_none())
                    || match pins.as_ref().and_then(|p| p.fast_legal(m)) {
                        Some(v) => v,
                        None => self.is_legal_pseudo(ctx, side, m),
                    }
            })
            .collect()
    }

    /// 合法手の候補。王手がかかっている場合、駒打ちは合駒で防げるマスだけに絞る
    /// （それ以外の駒打ちは自玉の王手を解消できないため、結果は変わらない）。
    fn candidate_moves(&self, ctx: &Ctx) -> Vec<Move> {
        let side = self.side_to_move;
        let drop_targets = match self.king[side.idx()] {
            Some(k) => {
                let (n, block) = self.scan_attacks(ctx, k, side.opp(), false);
                if n > 0 { block } else { ALL_SQUARES }
            }
            None => ALL_SQUARES,
        };
        let mut out = Vec::with_capacity(128);
        // 駒のあるマスだけを、マス番号の小さい順に見る
        let mut occ = self.occ;
        while occ != 0 {
            let from = occ.trailing_zeros() as Square;
            occ &= occ - 1;
            if let Some(p) = self.board[from as usize] {
                if p.side == side {
                    self.push_piece_moves(ctx, from, p, &mut out);
                }
            }
        }
        self.push_drops(ctx, drop_targets, &mut out);
        out
    }

    /// 手番 side の玉について、王手の駒・王手を解消できるマス・ピンされた駒を求める。
    /// 砲など間の駒を必要とする直線の駒がある場合と、玉がない場合は None（指して確かめる従来の方法を使う）。
    /// 2026-12-01：合法手の判定で毎回「指して自玉の利きを調べて戻す」のが重かったため追加。
    pub(crate) fn pin_info(&self, ctx: &Ctx, side: Side) -> Option<PinInfo> {
        if ctx.has_screens {
            return None;
        }
        let k = self.king[side.idx()]?;
        let by = side.opp();
        let si = by.idx();
        let mut info = PinInfo { king: k, checkers: 0, evade: 0, pinned: 0, lines: [(0, 0); 8], n_lines: 0 };
        for &(src, mask) in &ctx.attack_leaps[si * SQUARES + k as usize] {
            if let Some(p) = self.board[src as usize] {
                if p.side == by && (mask >> p.code()) & 1 != 0 {
                    info.checkers += 1;
                    info.evade |= 1u128 << src;
                }
            }
        }
        for (di, path, mask, inc) in &ctx.attack_rays[si * SQUARES + k as usize] {
            let rd = &ctx.ray_dirs[si][*di as usize];
            if rd.max_screens != 0 {
                return None;
            }
            let step = (path[0] as i32 - k as i32).abs();
            let attacks = |b: Square, code: u8| {
                let dist = ((b as i32 - k as i32).abs() / step) as u8;
                rd.caps.iter().any(|c| c.code == code && dist >= c.min && dist <= c.max)
            };
            let Some(b) = first_on_path(*mask, self.occ, *inc) else { continue };
            let p = self.board[b as usize].expect("占有ビットボードと盤面が不一致");
            if p.side == by {
                if attacks(b, p.code() as u8) {
                    info.checkers += 1;
                    info.evade |= before_on_path(*mask, b, *inc) | (1u128 << b);
                }
                continue;
            }
            // 自分の駒：その向こうで最初にぶつかる駒が、この直線で玉に利く相手の駒ならピン
            let beyond = *mask & !before_on_path(*mask, b, *inc) & !(1u128 << b);
            if let Some(b2) = first_on_path(beyond, self.occ, *inc) {
                let p2 = self.board[b2 as usize].expect("占有ビットボードと盤面が不一致");
                if p2.side == by && attacks(b2, p2.code() as u8) {
                    if info.n_lines >= info.lines.len() {
                        return None;
                    }
                    info.pinned |= 1u128 << b;
                    info.lines[info.n_lines] = (b, before_on_path(*mask, b2, *inc) | (1u128 << b2));
                    info.n_lines += 1;
                }
            }
        }
        Some(info)
    }

    fn is_legal_pseudo(&mut self, ctx: &Ctx, side: Side, m: Move) -> bool {
        if !ctx.has_screens && m.from.is_some() && m.from == self.king[side.idx()] {
            // 玉の移動：指さずに、玉を取り除いた盤で移動先に相手の利きがないかを調べる
            // （玉の後ろへ抜ける直線の利きも数える）。移動先の相手の駒は取られるので利きに数えない。
            let from = m.from.unwrap();
            let occ0 = self.occ;
            self.occ &= !(1u128 << from);
            let ok = !self.is_attacked(ctx, m.to, side.opp());
            self.occ = occ0;
            return ok;
        }
        // 砲などがなければ、駒打ちで自玉に新たな利きが生じることはない。
        let need_self_check = m.from.is_some() || ctx.has_screens || self.in_check(ctx, side);
        let u = self.do_move(ctx, m);
        let mut ok = !(need_self_check && self.in_check(ctx, side));
        if ok && m.from.is_none() && ctx.kinds[m.kind as usize].is_pawn {
            // 打歩詰め：歩を打って王手し、相手に合法な応手がなければ禁手。
            if self.in_check(ctx, side.opp()) && !self.has_legal_move(ctx) {
                ok = false;
            }
        }
        self.undo_move(m, u);
        ok
    }

    /// テスト用：前計算を使わず、全ての手を指して確かめる従来の方法の合法手。
    #[cfg(test)]
    pub(crate) fn legal_moves_slow(&mut self, ctx: &Ctx) -> Vec<Move> {
        let side = self.side_to_move;
        self.candidate_moves(ctx).into_iter().filter(|&m| self.is_legal_pseudo(ctx, side, m)).collect()
    }

    /// 手番側に合法手が一つでもあるか。
    pub fn has_legal_move(&mut self, ctx: &Ctx) -> bool {
        let side = self.side_to_move;
        // 玉の移動・駒取りから先に試すと、早く見つかることが多い。
        let mut cands = self.candidate_moves(ctx);
        cands.sort_by_key(|m| m.from.is_none());
        let pins = self.pin_info(ctx, side);
        cands.into_iter().any(|m| match pins.as_ref().and_then(|p| p.fast_legal(m)) {
            Some(v) => v,
            None => self.is_legal_pseudo(ctx, side, m),
        })
    }

    /// 持駒を1枚 from 側から to 側へ移す（盤面は変えない）。局面の鍵は差分で更新する。
    pub fn transfer_hand_one(&mut self, ctx: &Ctx, from: Side, to: Side, kind: KindId) {
        let k = kind as usize;
        let a = self.hands[from.idx()][k];
        let b = self.hands[to.idx()][k];
        assert!(a > 0, "移す持駒がありません");
        let delta = ctx.zh(from, kind, a) ^ ctx.zh(from, kind, a - 1) ^ ctx.zh(to, kind, b) ^ ctx.zh(to, kind, b + 1);
        self.hands[from.idx()][k] = a - 1;
        self.hands[to.idx()][k] = b + 1;
        self.key ^= delta;
        self.hand_key ^= delta;
    }

    /// side の玉の周囲8マスのうち、自分の駒がなく相手の利きもないマスの数（証明数の見積もり用。
    /// 玉自身が利きを遮っている分は考えない大まかな値）。
    pub fn king_free_squares(&self, ctx: &Ctx, side: Side) -> u32 {
        let k = match self.king[side.idx()] {
            Some(k) => k,
            None => return 0,
        };
        // 相手の全ての駒の利きを一度に求められれば、周りのマスはその集合で判定する（結果は下の方法と同じ）。
        // 2026-12-01：周りの8マスそれぞれに利きを調べるのが、詰みを見つける段階の約17%を占めていたため。
        if let Some(att) = self.attacked_squares(ctx, side.opp()) {
            let own = self.side_mask(side);
            let around = ctx.king_ring[k as usize] & !own;
            return (around & !att).count_ones();
        }
        self.king_free_squares_slow(ctx, side, k)
    }

    /// side の駒があるマスの集合。
    fn side_mask(&self, side: Side) -> u128 {
        let mut m = 0u128;
        let mut occ = self.occ;
        while occ != 0 {
            let sq = occ.trailing_zeros() as Square;
            occ &= occ - 1;
            if matches!(self.board[sq as usize], Some(p) if p.side == side) {
                m |= 1u128 << sq;
            }
        }
        m
    }

    /// by の駒が利いている（その駒で取れる）マスの集合。手の生成の表（ctx.gen）から求める。
    /// 砲など間の駒を必要とする直線や、2マス目以降だけに利く直線がある場合は None。
    fn attacked_squares(&self, ctx: &Ctx, by: Side) -> Option<u128> {
        if ctx.has_screens {
            return None;
        }
        let mut att = 0u128;
        let mut occ = self.occ;
        while occ != 0 {
            let from = occ.trailing_zeros() as Square;
            occ &= occ - 1;
            let p = match self.board[from as usize] {
                Some(p) if p.side == by => p,
                _ => continue,
            };
            for e in &ctx.gen[(p.code() * 2 + by.idx()) * SQUARES + from as usize] {
                match e {
                    GenElem::Leap(ts) => {
                        for &(to, _, cap) in ts {
                            if cap {
                                att |= 1u128 << to;
                            }
                        }
                    }
                    GenElem::Ray { mask, inc, min, screens, cap, .. } => {
                        if !*cap {
                            continue;
                        }
                        if *screens != 0 || *min > 1 {
                            return None;
                        }
                        // 経路は max までに切ってある。最初にぶつかる駒までの空きマスと、その駒のマスに利く。
                        att |= match first_on_path(*mask, self.occ, *inc) {
                            Some(b) => before_on_path(*mask, b, *inc) | (1u128 << b),
                            None => *mask,
                        };
                    }
                }
            }
        }
        Some(att)
    }

    /// king_free_squares の、周りのマスごとに利きを調べる方法（特殊な駒がある場合とテストの照合用）。
    pub(crate) fn king_free_squares_slow(&self, ctx: &Ctx, side: Side, k: Square) -> u32 {
        let (f, r) = (sq_file(k) as i8, sq_rank(k) as i8);
        let mut n = 0;
        for df in -1i8..=1 {
            for dr in -1i8..=1 {
                if df == 0 && dr == 0 {
                    continue;
                }
                let (nf, nr) = (f + df, r + dr);
                if !(1..=9).contains(&nf) || !(1..=9).contains(&nr) {
                    continue;
                }
                let sq = make_sq(nf as u8, nr as u8);
                if matches!(self.board[sq as usize], Some(p) if p.side == side) {
                    continue;
                }
                if !self.is_attacked(ctx, sq, side.opp()) {
                    n += 1;
                }
            }
        }
        n
    }

    /// 手番側の応手の有無を分類する：0＝合法手なし、1＝合法手は駒打ちだけ、2＝駒を動かす合法手あり。
    /// （手数の検証の1手詰め判定用。駒を動かす手を先に調べ、見つかればすぐ返す）
    pub fn reply_class(&mut self, ctx: &Ctx) -> u8 {
        let side = self.side_to_move;
        let mut cands = self.candidate_moves(ctx);
        cands.sort_by_key(|m| m.from.is_none());
        let mut class = 0;
        let pins = self.pin_info(ctx, side);
        for m in cands {
            if m.from.is_none() && class == 1 {
                continue;
            }
            let legal = match pins.as_ref().and_then(|p| p.fast_legal(m)) {
                Some(v) => v,
                None => self.is_legal_pseudo(ctx, side, m),
            };
            if legal {
                if m.from.is_some() {
                    return 2;
                }
                class = 1;
            }
        }
        class
    }

    /// 指し手 m の後、相手玉に王手がかかるか。
    pub fn gives_check(&mut self, ctx: &Ctx, m: Move) -> bool {
        let side = self.side_to_move;
        let u = self.do_move(ctx, m);
        let c = self.in_check(ctx, side.opp());
        self.undo_move(m, u);
        c
    }

    /// 詰将棋の手：攻め方は王手になる合法手のみ、玉方は全合法手。
    pub fn tsume_moves(&mut self, ctx: &Ctx) -> Vec<Move> {
        let side = self.side_to_move;
        if side == Side::Defender {
            return self.legal_moves(ctx);
        }
        let opp_king = match self.king[Side::Defender.idx()] {
            Some(k) => k,
            None => return Vec::new(),
        };
        let self_in_check = self.in_check(ctx, side);
        // 駒打ちを指さずに王手と分かるのは、砲などがない場合だけ
        let fast_drops = !ctx.has_screens && !self_in_check;
        // 盤上の駒の手も指さずに王手と確定できる場合：標準駒だけ・砲なし・攻め方の玉なし。
        // 直接の王手（移動後の駒が玉に利くマスへ動く）と開き王手を正確に求める。
        // （標準駒では、玉から見た直線上を玉から遠ざかる向きに動いて新たに直接の王手になることはない）
        let exact = fast_drops && ctx.std_only && self.king[side.idx()].is_none();
        let cands = if !self_in_check {
            // 盤上の駒の手と、王手になるマスだけへの駒打ち（玉から逆向きに求める）
            let mut c = Vec::with_capacity(128);
            // 駒のあるマスだけを、マス番号の小さい順に見る
            let mut occ = self.occ;
            while occ != 0 {
                let from = occ.trailing_zeros() as Square;
                occ &= occ - 1;
                if let Some(p) = self.board[from as usize] {
                    if p.side == side {
                        self.push_piece_moves(ctx, from, p, &mut c);
                    }
                }
            }
            // 指す前の絞り込み：移動後の駒が玉に直接利くマスへ動く手と、玉からの直線上にある駒の手
            // （開き王手などの可能性がある）だけを残す。残した手は下で実際に指して確かめる。
            let lines = self.king_lines(ctx, side, opp_king);
            let mut masks: Vec<Option<u128>> = vec![None; ctx.kind_count() * 2];
            let screens = ctx.has_screens;
            if exact {
                // 開き王手：玉から見て最初の駒が自分の駒で、その後ろに玉へ利く自分の直線の駒がある
                let disc = self.discoverers(ctx, side, opp_king);
                c.retain(|m| {
                    let from = match m.from {
                        Some(f) => f,
                        None => return true,
                    };
                    if disc.iter().any(|&(b, line)| b == from && line & (1u128 << m.to) == 0) {
                        return true;
                    }
                    let p = self.board[from as usize].expect("移動元に駒がありません");
                    let code = p.kind as usize * 2 + (p.promoted || m.promote) as usize;
                    let mask = *masks[code].get_or_insert_with(|| self.direct_check_mask(ctx, code, side, opp_king));
                    mask & (1u128 << m.to) != 0
                });
            } else {
            c.retain(|m| {
                let from = match m.from {
                    Some(f) => f,
                    None => return true,
                };
                if lines & (1u128 << from) != 0 {
                    return true;
                }
                // 砲などがあれば、玉からの直線上へ動く手は間の駒になって王手をかけ得る
                if screens && lines & (1u128 << m.to) != 0 {
                    return true;
                }
                let p = self.board[from as usize].expect("移動元に駒がありません");
                let code = p.kind as usize * 2 + (p.promoted || m.promote) as usize;
                let mask = *masks[code].get_or_insert_with(|| self.direct_check_mask(ctx, code, side, opp_king));
                mask & (1u128 << m.to) != 0
            });
            }
            for kind in 0..ctx.kind_count() {
                if self.hands[side.idx()][kind] == 0 || !ctx.kinds[kind].can_drop {
                    continue;
                }
                let mask = if screens {
                    // 砲などがある場合：打った駒が直接利くマス（間の駒の数も考える）と、
                    // 間の駒になり得る玉からの直線上のマス。打った後に実際に確かめる。
                    self.direct_check_mask(ctx, kind * 2, side, opp_king) | lines
                } else {
                    self.drop_check_mask(ctx, kind as KindId, side, opp_king)
                };
                if mask != 0 {
                    self.push_drops_kind(ctx, kind as KindId, mask, &mut c);
                }
            }
            c
        } else {
            self.candidate_moves(ctx)
        };
        let mut out = Vec::with_capacity(32);
        for m in cands {
            if exact && m.from.is_some() {
                out.push(m);
                continue;
            }
            if m.from.is_none() && fast_drops {
                // 駒打ち：王手になるマスだけを生成済み（自玉の安全も変わらない）
                if ctx.kinds[m.kind as usize].is_pawn {
                    // 打歩詰めの検査
                    let u = self.do_move(ctx, m);
                    let mate = !self.has_legal_move(ctx);
                    self.undo_move(m, u);
                    if mate {
                        continue;
                    }
                }
                out.push(m);
                continue;
            }
            let u = self.do_move(ctx, m);
            let ok = !self.in_check(ctx, side) && self.in_check(ctx, side.opp());
            let ok = ok
                && !(m.from.is_none() && ctx.kinds[m.kind as usize].is_pawn && !self.has_legal_move(ctx));
            self.undo_move(m, u);
            if ok {
                out.push(m);
            }
        }
        out
    }
}

/// 盤上の全マス（0～80ビット）。
pub const ALL_SQUARES: u128 = (1u128 << SQUARES) - 1;
