//! 手数の検証：攻め方最短・玉方最長の詰み手数と、その手順を求める（仕様 第12節・第13節）。
//!
//! df-pn は「詰むかどうか」を速く決めるが、手数の最短・最長は保証しない。ここでは
//! 「r 手以内に詰むか」を手数制限付きの df-pn で調べ、r = 1, 3, 5, … と増やして最初に詰む r を
//! 最短手数とする（玉方は詰みを最も遅らせる応手を選ぶ前提）。
//! 証明・反証は手数ごとに記録し、持ち駒の優越関係と手数の単調性で使い回す：
//!   r 手以内に詰む（持駒 H）→ 持駒 ≥ H、手数 ≥ r でも詰む
//!   r 手以内に詰まない（持駒 H）→ 持駒 ≤ H、手数 ≤ r でも詰まない
//!
//! 無駄合いの扱い（rule）：
//! - Include：合法な合駒をすべて玉方の応手に含める（初版の既定）。
//! - Exclude：無駄合いと判定した合駒は玉方の応手に数えない。
//!   判定基準 v2：王手に対する「持駒を打つ合駒」で、遠くから王手していた駒（玉から見て合駒の
//!   向こう側の駒）がその合駒を取り（成・不成とも調べる）、取った駒を攻め方の持駒から除いて
//!   玉方へ返した局面が、合駒をする前の局面と同じ残り手数以内に詰むもの
//!   （合駒が手数を延ばすだけで、取った駒を使わずに詰むもの）。
//!   移動合・別の駒による捕獲は対象外（その合駒は有効な応手として残す＝判定保留側に倒す）。
//!   玉方の応手が無駄合いだけなら、その局面は詰み（以下無駄合い）とする。
//!   （v1 は合駒と駒取りの2手を差し引いた手数で判定していたため、遠くからの王手への合駒を
//!     有効と誤判定し、手数が長く出た。）
//!   探索では、合駒の直後の局面を「無駄合いを示す（仮の局面が詰む）か、実際に詰ます」の
//!   どちらかを攻め方が示せばよい合成の局面（Syn）として扱い、必要な分だけ判定する。
//!   取るたびに王手の駒が玉に近づくため、判定の入れ子は有限回で終わる。
//!
//! 循環：手順上の局面へ戻る手は詰みと認めない。その反証は経路に依存するため記録しない。

use crate::clock::Clock;
use crate::fasthash::FastMap as HashMap;
use crate::piece::{KindId, Side};
use crate::position::{sq_file, sq_rank, Ctx, Key, Move, Position, Square};
use crate::solver::tt::HandCodec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MudaaiRule {
    Include,
    /// 基準 v2：合駒を取る駒は、遠くから王手していた駒（玉から見て合駒の向こう側の駒）に限る。
    Exclude,
    /// 基準 v3（試作、2026-12-02）：合駒を取る駒を、取って王手になるなら攻め方のどの駒でもよいとする。
    /// ほかは v2 と同じ（取った駒を玉方へ返した局面が、合駒をする前と同じ残り手数以内に詰めば無駄合い）。
    /// SeoTsume が無駄合いとして数えない合駒（遠くの王手への合駒を別の駒で取る形）に合わせるため。
    ExcludeAny,
}

impl MudaaiRule {
    pub fn describe(self) -> &'static str {
        match self {
            MudaaiRule::Include => "無駄合い込み",
            MudaaiRule::Exclude => "無駄合い除外（基準 v2：取った合駒を玉方に返しても同じ手数以内に詰む持駒の合駒）",
            MudaaiRule::ExcludeAny => "無駄合い除外（基準 v3・試作：どの駒で取っても、取った合駒を玉方に返して同じ手数以内に詰む持駒の合駒）",
        }
    }

    /// 無駄合いを玉方の応手から除く規則か（v2・v3）。
    pub fn excludes(self) -> bool {
        self != MudaaiRule::Include
    }
}

#[derive(Clone, Debug)]
pub struct LengthLimits {
    pub max_plies: u32,
    pub max_nodes: u64,
    pub max_seconds: Option<f64>,
    /// 記録に使うメモリの目安（MiB）。超えたら確定していない記録を捨て、確定した記録だけで
    /// 上限に達したら「未確認（メモリ上限）」とする。
    pub max_memory_mib: u64,
    /// 外部からの中止の指示（USI の stop など）。立つと「中止の指示」で打ち切る。
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// 途中経過用の数え札：調べた局面数を約1024局面ごとに足す（並列では全スレッドの合計。USI の info 用）。
    pub progress: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
}

impl Default for LengthLimits {
    fn default() -> Self {
        LengthLimits { max_plies: 99, max_nodes: u64::MAX, max_seconds: Some(120.0), max_memory_mib: 512, stop: None, progress: None }
    }
}

#[derive(Clone, Debug)]
pub struct LengthResult {
    /// 確認できた最短手数（攻め方最短・玉方最長）。None は未確認（上限到達など）。
    pub plies: Option<u32>,
    /// その手数の手順（玉方は最長の応手）。
    pub line: Vec<Move>,
    /// 手順の後、玉方に残る応手が無駄合いだけか（「以下無駄合い」）。
    pub ends_with_mudaai: bool,
    /// 確認できた手数の上限（この手数以内に詰む。最短かどうかは plies が Some のときだけ確定）。
    pub upper_bound: Option<u32>,
    /// 上限の手数の手順（候補。最短・最長は未確認）。
    pub upper_line: Vec<Move>,
    /// 未確認の理由。
    pub reason: Option<String>,
    /// 確定した手数の独立した検査の結果（検査していなければ None）
    pub check: Option<crate::solver::lencheck::CheckOutcome>,
    pub nodes: u64,
    pub elapsed_seconds: f64,
}

/// 探索する局面の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// 攻め方の手番
    Or,
    /// 玉方の手番
    And,
    /// 合駒の直後（攻め方の手番）。合駒のマスと種類を持つ。r は合駒をする前の残り手数。
    Syn(Square, KindId),
}

/// 反証（詰まない）が依存する手順上の局面（千日手：手順上の局面へ戻る手を詰みと認めないため）。
/// 依存する局面がなければ、どの経路でも成り立つ反証。依存する局面が全て今の手順上にあれば、
/// その反証は今の経路でも成り立つ（手順上の局面が増えても攻め方の手は増えない）。
/// 依存する局面が DEP_MAX を超えたら over（使い回さない）。打ち切りなど確定でない値も over とする。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dep {
    keys: [Key; DEP_MAX],
    n: u8,
    over: bool,
}

const DEP_MAX: usize = 4;

impl Dep {
    const NONE: Dep = Dep { keys: [0; DEP_MAX], n: 0, over: false };
    const OVER: Dep = Dep { keys: [0; DEP_MAX], n: 0, over: true };

    fn one(k: Key) -> Dep {
        let mut d = Dep::NONE;
        d.keys[0] = k;
        d.n = 1;
        d
    }

    /// 経路に依存しないか
    fn is_none(&self) -> bool {
        self.n == 0 && !self.over
    }

    /// 依存の大きさ（小さいほど使い回しやすい）
    fn size(&self) -> usize {
        if self.over { usize::MAX } else { self.n as usize }
    }

    fn keys(&self) -> &[Key] {
        &self.keys[..self.n as usize]
    }

    fn union(self, o: Dep) -> Dep {
        if self.over || o.over {
            return Dep::OVER;
        }
        let mut d = self;
        for &k in o.keys() {
            if !d.keys().contains(&k) {
                if d.n as usize >= DEP_MAX {
                    return Dep::OVER;
                }
                d.keys[d.n as usize] = k;
                d.n += 1;
            }
        }
        d
    }

    /// 自分自身への戻りは、自分の反証には依存として残さない（自分から自分へ戻る手順は詰みにならない）
    fn without(self, k: Key) -> Dep {
        if self.over {
            return self;
        }
        let mut d = Dep::NONE;
        for &x in self.keys() {
            if x != k {
                d.keys[d.n as usize] = x;
                d.n += 1;
            }
        }
        d
    }
}

/// 深さ優先の結果。Disproven の値は反証が依存する手順上の局面。
#[derive(Clone, Copy, Debug)]
enum Small {
    /// 詰み。値は実際に詰ませた手数（上限 r 以下）と証明駒。
    Proven(u32, u128),
    Disproven(Dep),
    Unknown,
}

/// 子への移り方。
#[derive(Clone, Copy, Debug)]
enum Step {
    Play(Move),
    /// 同じ局面のまま通常の攻め方の手番として扱う（Syn → Or）
    AsOr,
    /// 合駒を取り、取った駒を攻め方の持駒から玉方へ返す（Syn → And の仮の局面）
    Virtual(Move, KindId),
}

#[derive(Clone, Copy, Debug)]
struct Child {
    step: Step,
    kind: Kind,
    r: u32,
}

enum Undo {
    Play(Move, crate::position::Undo),
    None,
    Virtual(Move, crate::position::Undo, KindId),
}

const INF: u64 = 1 << 40;
/// 外から中止されたときの理由（並列探索の中で使い、結果には出さない）
const CANCELLED: &str = "中止";
/// 外部からの中止の指示（LengthLimits::stop）で打ち切ったときの理由
pub const STOPPED: &str = "中止の指示";
const SYN_SALT: u128 = 0x5A5A_1234_9876_ABCD_0F0F_F0F0_1357_9BDF;
/// 記録1件あたりの推定使用量（バイト）。
const TT_ENTRY_BYTES: u64 = 160;
const MONO_ENTRY_BYTES: u64 = 120;
const LEAF_ENTRY_BYTES: u64 = 64;

type MonoItem = (u128, u32, bool);

/// 1つの盤面の確定記録の一覧。2件までは表の中に直接置き、参照時のメモリ読み込みを減らす。
#[derive(Default)]
struct MonoList {
    a: [MonoItem; 2],
    n: u8,
    more: Vec<MonoItem>,
}

impl MonoList {
    fn iter(&self) -> impl Iterator<Item = &MonoItem> {
        self.a[..(self.n as usize).min(2)].iter().chain(self.more.iter())
    }
    fn len(&self) -> usize {
        self.n as usize
    }
    fn push(&mut self, x: MonoItem) {
        if (self.n as usize) < 2 {
            self.a[self.n as usize] = x;
        } else {
            self.more.push(x);
        }
        self.n = self.n.saturating_add(1);
    }
    fn retain(&mut self, mut f: impl FnMut(&MonoItem) -> bool) {
        if self.n == 0 {
            return;
        }
        let kept: Vec<MonoItem> = self.iter().copied().filter(|x| f(x)).collect();
        if kept.len() == self.n as usize {
            return;
        }
        *self = MonoList::default();
        for x in kept {
            self.push(x);
        }
    }
}

/// 単一の探索の開始時に用意しておく記録の表の件数（TSUME_RESERVE で変更可）。
const TABLE_RESERVE: usize = 1 << 17;

/// 玉の逃げ道の数の控えの件数（2の15乗、256KiB）。
/// 報告問題の詰みを見つけるまで：大きな表 0.421秒 → 控えなし 0.379秒 → この控え 0.346秒（局面数は同じ）。
/// 2の20乗では 0.419秒に戻った（CPU のキャッシュに収まらない）。2026-11-22 計測。
const FREE_MEMO_SIZE: usize = 1 << 15;

pub struct LengthSearch<'a> {
    ctx: &'a Ctx,
    rule: MudaaiRule,
    limits: LengthLimits,
    /// (局面の鍵, 残り手数) → (pn, dn)（未確定の値）
    tt: HashMap<(Key, u32), (u64, u64)>,
    /// 経路に依存する反証：（局面の鍵, 残り手数）→ 依存する手順上の局面
    tent: HashMap<(Key, u32), Dep>,
    /// 盤面（持駒を区別しない）→ 「詰まない」と分かったときに玉方が逃れた応手（最大4件。独立した検査のヒント用）
    escapes: HashMap<u64, Vec<Move>>,
    /// 独立した検査の開始時の escapes の写し。検査中の証明書の探索で記録が増えて整理されても、
    /// 確定の探索が使った逃れをヒントとして使えるよう、検査が終わるまで消さない
    escapes_base: HashMap<u64, Vec<Move>>,
    /// 盤面（と種類）の鍵 → 確定した結果の一覧（攻め方の持駒, 残り手数, 詰みか）
    mono: HashMap<u64, MonoList>,
    mono_count: usize,
    codec: HandCodec,
    /// 手順上の局面（短いので配列を順に調べる）
    path: Vec<Key>,
    /// 1手詰め判定用：王手の後の局面（玉方の手番）→ 応手の分類（Position::reply_class）
    leaf: HashMap<Key, u8>,
    next_limit_check: u64,
    /// 途中経過の数え札に足し終えた局面数
    progress_reported: u64,
    /// 合駒を段階的に展開するか。根の最初の確認（詰みを見つける探索）では既定で有効
    /// （TSUME_STAGED=0 で無効）、それ以外は既定で無効（TSUME_STAGED=1 で常に有効）。
    staged: bool,
    /// この残り手数以下の局面は深さ優先で解く。
    pub small_depth: u32,
    /// 二重カウント対策。根の最初の確認（詰みを見つける探索）だけ有効（TSUME_DC=0 で無効、
    /// TSUME_DC=2 で常に有効）。詰まないことの確認では遅くなったため使わない。
    dc: bool,
    /// 証明数の初期値の見積もり（df-pn+）。根の最初の確認（詰みを見つける探索）だけ有効
    /// （TSUME_INITPN=0 で無効）。詰まないことの確認では遅くなったため使わない。
    init_pn: bool,
    /// 品質優先の手順の枠（それまでの探索局面数の合計で表す）。枠を過ぎると確認1回の局面数を小さく抑える
    /// （quality の間だけ有限）。経過秒で決めると PC の混み具合で手順が変わるため、局面数で決める（2026-12-05）。
    q_deadline: f64,
    /// 品質優先の手順の最初の確認で、二重カウント対策を使うかの上書き（None なら既定・環境変数に従う）
    pub q_dc: Option<bool>,
    /// 玉の逃げ道の数の小さな控え（直接写像。上位56ビットが鍵の照合用、下位8ビットが数）。
    /// 大きな表より CPU のキャッシュに収まりやすい。参照は &self から行うため Cell。
    free_memo: Vec<std::cell::Cell<u64>>,
    pub nodes: u64,
    /// 外から探索を中止させる旗（並列探索で、他のスレッドが結論を出したとき）
    pub cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// 手数の上限が分かるたびに呼ぶ（手数、候補の手順、経過秒）。
    pub on_candidate: Option<Box<dyn FnMut(u32, &[Move], f64) + Send + 'a>>,
    upper: Option<(u32, Vec<Move>)>,
    aborted: Option<String>,
    start: Clock,
    root_key: Key,
}

impl<'a> LengthSearch<'a> {
    pub fn new(ctx: &'a Ctx, rule: MudaaiRule, limits: LengthLimits) -> Self {
        LengthSearch {
            ctx,
            rule,
            limits,
            tt: HashMap::default(),
            tent: HashMap::default(),
            escapes: HashMap::default(),
            escapes_base: HashMap::default(),
            mono: HashMap::default(),
            mono_count: 0,
            codec: HandCodec::new(&ctx.inventory).expect("持ち駒の符号化に未対応"),
            path: Vec::with_capacity(128),
            leaf: HashMap::default(),
            next_limit_check: 0,
            progress_reported: 0,
            staged: std::env::var("TSUME_STAGED").map_or(false, |v| v == "1"),
            init_pn: false,
            q_deadline: f64::INFINITY,
            q_dc: None,
            free_memo: (0..FREE_MEMO_SIZE).map(|_| std::cell::Cell::new(0)).collect(),

            dc: std::env::var("TSUME_DC").map_or(false, |v| v == "2"),
            small_depth: std::env::var("TSUME_SMALL").ok().and_then(|v| v.parse().ok()).unwrap_or(5),
            nodes: 0,
            on_candidate: None,
            cancel: None,
            upper: None,
            aborted: None,
            start: Clock::start(),
            root_key: 0,
        }
    }

    fn check_limits(&mut self) -> bool {
        if self.aborted.is_some() {
            return true;
        }
        if self.nodes >= self.limits.max_nodes {
            self.aborted = Some("探索局面数の上限に到達".into());
        } else if self.nodes >= self.next_limit_check {
            self.next_limit_check = self.nodes + 1024;
            if let Some(p) = &self.limits.progress {
                p.fetch_add(self.nodes.saturating_sub(self.progress_reported), std::sync::atomic::Ordering::Relaxed);
                self.progress_reported = self.nodes;
            }
            if let Some(c) = &self.cancel {
                if c.load(std::sync::atomic::Ordering::Relaxed) {
                    self.aborted = Some(CANCELLED.into());
                    return true;
                }
            }
            if let Some(c) = &self.limits.stop {
                if c.load(std::sync::atomic::Ordering::Relaxed) {
                    self.aborted = Some(STOPPED.into());
                    return true;
                }
            }
            if let Some(t) = self.limits.max_seconds {
                if self.start.elapsed_seconds() >= t {
                    self.aborted = Some("時間上限に到達".into());
                }
            }
            let budget = self.limits.max_memory_mib * 1024 * 1024 * 3 / 4;
            let used = |me: &Self| {
                (me.tt.len() + me.tent.len() + me.escapes.len() + me.escapes_base.len()) as u64 * TT_ENTRY_BYTES
                    + me.leaf.len() as u64 * LEAF_ENTRY_BYTES
                    + me.mono_count as u64 * MONO_ENTRY_BYTES
            };
            if used(self) > budget {
                if std::env::var_os("TSUME_DEBUG").is_some() {
                    eprintln!("[調査] 記録の整理：tt {} tent {} escapes {} leaf {} mono {}、{} 局面", self.tt.len(), self.tent.len(), self.escapes.len(), self.leaf.len(), self.mono_count, self.nodes);
                }
                // 確定していない記録を捨てる。経路に依存する反証（tent）と逃れの応手（escapes）は
                // 独立した検査のヒントになるので、それ自体が予算の4分の1を超えたときだけ捨てる
                self.tt.clear();
                self.leaf.clear();
                if (self.tent.len() + self.escapes.len()) as u64 * TT_ENTRY_BYTES > budget / 4 {
                    self.tent.clear();
                    self.escapes.clear();
                }
                if self.mono_count as u64 * MONO_ENTRY_BYTES > budget / 2 {
                    self.prune_mono(budget / 4);
                }
            }
        }
        self.aborted.is_some()
    }

    /// 確定した記録を、残り手数の少ないもの（調べ直しが安いもの）から捨て、target バイト以下にする。
    /// 記録は探索の近道にすぎないので、捨てても結果の正しさは変わらない。
    fn prune_mono(&mut self, target: u64) {
        let mut limit = 0u32;
        while self.mono_count as u64 * MONO_ENTRY_BYTES > target {
            if limit > self.limits.max_plies {
                self.aborted = Some("メモリ上限に到達".into());
                return;
            }
            let mut count = 0usize;
            self.mono.retain(|_, list| {
                list.retain(|&(_, er, _)| er > limit);
                count += list.len();
                list.len() > 0
            });
            self.mono_count = count;
            limit += 1;
        }
        self.mono.shrink_to_fit();
        if std::env::var_os("TSUME_DEBUG").is_some() {
            eprintln!("[調査] 確定記録を整理：残り手数 {} 以下を削除、残り {} 件", limit - 1, self.mono_count);
        }
    }

    // ---------- 局面の移動 ----------
    fn apply(&self, pos: &mut Position, step: Step) -> Undo {
        let ctx = self.ctx;
        match step {
            Step::Play(m) => Undo::Play(m, pos.do_move(ctx, m)),
            Step::AsOr => Undo::None,
            Step::Virtual(c, k) => {
                let u = pos.do_move(ctx, c);
                pos.transfer_hand_one(ctx, Side::Attacker, Side::Defender, k);
                Undo::Virtual(c, u, k)
            }
        }
    }

    fn unapply(&self, pos: &mut Position, u: Undo) {
        match u {
            Undo::Play(m, u) => pos.undo_move(m, u),
            Undo::None => {}
            Undo::Virtual(c, u, k) => {
                // 持駒の返還を取り消してから駒取りを戻す
                pos.transfer_hand_one(self.ctx, Side::Defender, Side::Attacker, k);
                pos.undo_move(c, u);
            }
        }
    }

    /// 合駒（マス s）の直後の局面で、遠くから王手していた駒による s の駒取り（成・不成とも）。
    /// 基準 v3（ExcludeAny）では、王手になる取り方なら攻め方のどの駒による取りも含める。
    fn beyond_captures(&self, pos: &mut Position, s: Square) -> Vec<Move> {
        let ctx = self.ctx;
        let king = match pos.king_sq(ctx, Side::Defender) {
            Some(k) => k,
            None => return Vec::new(),
        };
        let (kf, kr) = (sq_file(king) as i32, sq_rank(king) as i32);
        let (mf, mr) = (sq_file(s) as i32, sq_rank(s) as i32);
        let beyond = |from: Square| {
            let (ff, fr) = (sq_file(from) as i32, sq_rank(from) as i32);
            let (d1f, d1r) = (mf - kf, mr - kr);
            let (d2f, d2r) = (ff - mf, fr - mr);
            d1f * d2r == d1r * d2f && d1f.signum() == d2f.signum() && d1r.signum() == d2r.signum()
        };
        // 全王手を作らず、合駒の向こう側にある攻め方の駒（v3 は全ての攻め方の駒）から s へ動く手だけを調べる
        let any = self.rule == MudaaiRule::ExcludeAny;
        let mut out = Vec::new();
        for from in 0..crate::position::SQUARES as Square {
            match pos.board[from as usize] {
                Some(p) if p.side == Side::Attacker && (any || beyond(from)) => {}
                _ => continue,
            }
            for c in pos.moves_from(ctx, from) {
                if c.to != s {
                    continue;
                }
                let u = pos.do_move(ctx, c);
                let ok = !pos.in_check(ctx, Side::Attacker) && pos.in_check(ctx, Side::Defender);
                pos.undo_move(c, u);
                if ok {
                    out.push(c);
                }
            }
        }
        out
    }

    // ---------- 子の生成 ----------
    /// 子の一覧。Err(true) は詰み確定、Err(false) は不詰確定。
    fn children(&self, pos: &mut Position, kind: Kind, r: u32) -> Result<Vec<Child>, bool> {
        let ctx = self.ctx;
        match kind {
            Kind::Or => {
                if r == 0 {
                    return Err(false);
                }
                let mut moves = pos.tsume_moves(ctx);
                if moves.is_empty() {
                    return Err(false);
                }
                moves.sort_by_key(|m| (!m.promote, pos.board[m.to as usize].is_none()));
                Ok(moves.into_iter().map(|m| Child { step: Step::Play(m), kind: Kind::And, r: r - 1 }).collect())
            }
            Kind::And => {
                if r == 0 {
                    // 残り0手：駒を動かす応手があれば（無駄合い込みなら合駒も）逃れ、応手がなければ詰み。
                    // 合駒だけが残る場合（無駄合い除外）は、合成の局面で判定するため下へ進む。
                    let class = match self.leaf.get(&pos.key) {
                        Some(&c) => c,
                        None => pos.reply_class(ctx),
                    };
                    match class {
                        0 => return Err(true),
                        1 if self.rule.excludes() => {}
                        _ => return Err(false),
                    }
                }
                let moves = pos.tsume_moves(ctx);
                if moves.is_empty() {
                    return Err(true); // 詰み
                }
                let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
                let mut out = Vec::with_capacity(moves.len());
                for m in moves {
                    if m.from.is_none() && block & (1u128 << m.to) != 0 {
                        // 合駒：無駄合いかどうかは合成の局面で判定する（残り手数は合駒の前の r）
                        out.push(Child { step: Step::Play(m), kind: Kind::Syn(m.to, m.kind), r });
                    } else if r == 0 {
                        return Err(false); // 無駄合いでない応手が残る
                    } else {
                        out.push(Child { step: Step::Play(m), kind: Kind::Or, r: r - 1 });
                    }
                }
                Ok(out)
            }
            Kind::Syn(s, k) => {
                let mut out: Vec<Child> = self
                    .beyond_captures(pos, s)
                    .into_iter()
                    .map(|c| Child { step: Step::Virtual(c, k), kind: Kind::And, r })
                    .collect();
                if r >= 1 {
                    out.push(Child { step: Step::AsOr, kind: Kind::Or, r: r - 1 });
                }
                if out.is_empty() {
                    return Err(false);
                }
                Ok(out)
            }
        }
    }

    // ---------- 記録 ----------
    /// 合成の局面の鍵の補正値。合駒のマスと種類ごとに変える（同じ局面でも合駒の位置が違えば別の局面）。
    fn syn_salt(sq: Square, k: KindId) -> Key {
        let x = (sq as u128) << 8 | k as u128;
        SYN_SALT ^ x.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C834)
    }

    fn tt_key(pos: &Position, kind: Kind) -> Key {
        match kind {
            Kind::Syn(sq, k) => pos.key ^ Self::syn_salt(sq, k),
            _ => pos.key,
        }
    }

    fn mono_key(pos: &Position, kind: Kind) -> u64 {
        let mut k = pos.board_key();
        if let Kind::Syn(sq, kd) = kind {
            k ^= Self::syn_salt(sq, kd);
        }
        (k as u64) ^ ((k >> 64) as u64)
    }

    fn lookup(&self, pos: &Position, kind: Kind, r: u32) -> (u64, u64, Dep) {
        if !matches!(kind, Kind::Syn(..)) && self.path.contains(&pos.key) {
            // 手順上の局面へ戻った：この経路では詰まない（その局面に依存）
            return (INF, 0, Dep::one(pos.key));
        }
        if let Some(list) = self.mono.get(&Self::mono_key(pos, kind)) {
            let h = self.codec.pack(&pos.hands[Side::Attacker.idx()]);
            for &(eh, er, proof) in list.iter() {
                if proof && er <= r && self.codec.le(eh, h) {
                    return (0, INF, Dep::NONE);
                }
                if !proof && r <= er && self.codec.le(h, eh) {
                    return (INF, 0, Dep::NONE);
                }
            }
        }
        // 経路に依存する反証：依存する局面が全て今の手順上にあれば使える
        if let Some(d) = self.tent.get(&(Self::tt_key(pos, kind), r)) {
            if d.keys().iter().all(|k| self.path.contains(k)) {
                return (INF, 0, *d);
            }
        }
        if r <= self.small_depth {
            // 深さ優先で扱う残り手数では未確定の記録を作らない
            return (1, 1, Dep::NONE);
        }
        match self.tt.get(&(Self::tt_key(pos, kind), r)) {
            Some(&(pn, dn)) => (pn, dn, Dep::NONE),
            // 初めての玉方の局面：証明数を玉の逃げ道の数の2倍で見積もる（df-pn+。1以上なので正しさは変わらない）
            // 控えは小さな固定サイズの表（free_memo）にする。全局面を覚える大きな表は、参照の方が
            // 数える計算より遅かった（2026-11-22 計測）
            None if kind == Kind::And && self.init_pn => {
                ((2 * self.king_free(pos)).max(1), 1, Dep::NONE)
            }
            None => (1, 1, Dep::NONE),
        }
    }

    /// 玉方の玉の逃げ道の数（小さな控えを先に見る）。
    /// 控えは上位56ビットで照合する。まれに別の局面の値を返しうるが、使い道は証明数の見積もり
    /// （探索の順序）だけなので、詰み・不詰の判定の正しさは変わらない。
    /// 照合部が0の局面は、空の欄と区別できないので 0x100 を立てて記録し、常に数え直す。
    fn king_free(&self, pos: &Position) -> u64 {
        let n = self.free_memo.len();
        let h = (pos.key as u64) ^ ((pos.key >> 64) as u64);
        let tag = h & !0xFF;
        let cell = &self.free_memo[(h >> 8) as usize & (n - 1)];
        let e = cell.get();
        if e != 0 && e & !0xFF == tag {
            return e & 0xFF;
        }
        let f = pos.king_free_squares(self.ctx, Side::Defender) as u64;
        cell.set(tag | f | if tag == 0 { 0x100 } else { 0 });
        f
    }

    /// 攻め方の持駒（詰めた値）。
    fn hand_now(&self, pos: &Position) -> u128 {
        self.codec.pack(&pos.hands[Side::Attacker.idx()])
    }

    /// 記録から、この局面が r 手以内に詰むことを示す証明のうち最も短いものの (手数, 証明駒)。
    fn proof_info(&self, pos: &Position, kind: Kind, r: u32) -> Option<(u32, u128)> {
        let list = self.mono.get(&Self::mono_key(pos, kind))?;
        let h = self.hand_now(pos);
        list.iter()
            .filter(|&&(eh, er, proof)| proof && er <= r && self.codec.le(eh, h))
            .map(|&(eh, er, _)| (er, eh))
            .min_by_key(|x| x.0)
    }

    fn proof_depth(&self, pos: &Position, kind: Kind, r: u32) -> Option<u32> {
        self.proof_info(pos, kind, r).map(|x| x.0)
    }

    /// 子の証明駒 ph を、手を指す前の局面 pos の証明駒に直す。
    /// 攻め方の手なら打った駒を1枚足し、取った駒を1枚引く。上限は実際の持駒。
    /// 玉方の手・合駒を取って返す仮の局面・同じ局面の扱い替えでは、攻め方の持駒は変わらない。
    fn lift(&self, pos: &Position, step: Step, ph: u128) -> u128 {
        let codec = &self.codec;
        let mut p = ph;
        if let Step::Play(m) = step {
            if pos.side_to_move == Side::Attacker {
                match m.from {
                    None => {
                        let k = m.kind as usize;
                        p = codec.set(p, k, codec.get(p, k).saturating_add(1));
                    }
                    Some(_) => {
                        if let Some(c) = pos.board[m.to as usize] {
                            let k = c.kind as usize;
                            p = codec.set(p, k, codec.get(p, k).saturating_sub(1));
                        }
                    }
                }
            }
        }
        codec.min(p, self.hand_now(pos))
    }

    /// 玉方の手番の証明駒の仕上げ：合駒ができる王手なら、玉方が持っていない種類の駒は
    /// 攻め方の持駒の全数を必要とする（少なければ玉方がその駒で合駒できてしまう）。
    fn and_close(&self, pos: &Position, acc: u128) -> u128 {
        let ctx = self.ctx;
        let hand = &pos.hands[Side::Attacker.idx()];
        let mut ph = acc;
        if pos.check_block_mask(ctx) != 0 {
            let dh = &pos.hands[Side::Defender.idx()];
            for k in 0..ctx.kind_count() {
                if ctx.kinds[k].can_drop && dh[k] == 0 {
                    ph = self.codec.set(ph, k, hand[k]);
                }
            }
        }
        self.codec.min(ph, self.hand_now(pos))
    }

    /// 子の局面の証明を、親の局面の (手数, 証明駒) に直す（記録がなければ上限の手数と実際の持駒）。
    fn child_proof(&mut self, pos: &mut Position, r: u32, c: Child) -> (u32, u128) {
        let u = self.apply(pos, c.step);
        let (d, ph) = self.proof_info(pos, c.kind, c.r).unwrap_or((c.r, self.hand_now(pos)));
        self.unapply(pos, u);
        (d + (r - c.r), self.lift(pos, c.step, ph))
    }

    /// 証明を記録する。d は実際に詰ませた手数（r 以下）、ph は証明駒（この持駒以上なら詰む）。
    fn record_proof(&mut self, pos: &Position, kind: Kind, r: u32, d: u32, ph: u128) {
        self.store(pos, kind, d, true, ph);
        self.tt.remove(&(Self::tt_key(pos, kind), r));
    }

    fn record(&mut self, pos: &Position, kind: Kind, r: u32, proof: bool) {
        let h = self.hand_now(pos);
        self.store(pos, kind, r, proof, h);
        self.tt.remove(&(Self::tt_key(pos, kind), r));
    }

    fn store(&mut self, pos: &Position, kind: Kind, r: u32, proof: bool, h: u128) {
        let codec = &self.codec;
        let list = self.mono.entry(Self::mono_key(pos, kind)).or_default();
        let before = list.len();
        // 新しい結果に含まれる（より弱い）記録は消す
        list.retain(|&(eh, er, p)| {
            if p != proof {
                return true;
            }
            if proof { !(r <= er && codec.le(h, eh)) } else { !(er <= r && codec.le(eh, h)) }
        });
        list.push((h, r, proof));
        self.mono_count = self.mono_count + list.len() - before;
    }

    /// 玉方の手番の局面で、逃れた応手を記録する（独立した検査のヒント用。盤面ごとに最大4件）。
    fn note_escape(&mut self, pos: &Position, m: Move) {
        let list = self.escapes.entry(Self::mono_key(pos, Kind::And)).or_default();
        if !list.contains(&m) {
            if list.len() >= 4 {
                list.remove(0);
            }
            list.push(m);
        }
    }

    /// 反証を記録する：経路に依存しなければ確定の記録、依存する局面が分かっていれば経路依存の記録。
    fn record_disproof(&mut self, pos: &Position, kind: Kind, r: u32, dep: Dep) {
        if dep.is_none() {
            self.record(pos, kind, r, false);
        } else if !dep.over {
            self.tent.insert((Self::tt_key(pos, kind), r), dep);
        }
    }

    // ---------- 手数制限付き df-pn ----------
    /// 返り値 (pn, dn, 反証が依存する手順上の局面)
    fn mid(&mut self, pos: &mut Position, kind: Kind, r: u32, th_pn: u64, th_dn: u64) -> (u64, u64, Dep) {
        self.nodes += 1;
        let (pn0, dn0, dep0) = self.lookup(pos, kind, r);
        if pn0 == 0 || dn0 == 0 {
            return (pn0, dn0, dep0);
        }
        if self.check_limits() {
            return (pn0, dn0, Dep::OVER);
        }
        if r <= self.small_depth {
            // 残り手数が少ない局面は df-pn の再展開を避け、単純な深さ優先で決める
            return match self.dfs(pos, kind, r) {
                Small::Proven(..) => (0, INF, Dep::NONE),
                Small::Disproven(dep) => (INF, 0, dep),
                Small::Unknown => (pn0, dn0, Dep::OVER),
            };
        }
        if kind == Kind::Or && r == 1 {
            // 1手詰めの判定は子の局面を記録せずに直接行う（葉の局面の記録を減らす）
            match self.mate_in_one(pos) {
                Some(Some(ph)) => {
                    self.record_proof(pos, kind, r, 1, ph);
                    return (0, INF, Dep::NONE);
                }
                Some(None) => {
                    self.record(pos, kind, r, false);
                    return (INF, 0, Dep::NONE);
                }
                None => {}
            }
        }
        let mut children = match self.children(pos, kind, r) {
            Ok(c) => c,
            Err(proof) => {
                // 子がないまま詰み＝玉方に応手がない（0手）
                if proof {
                    let ph = self.and_close(pos, 0);
                    self.record_proof(pos, kind, r, 0, ph);
                } else {
                    self.record(pos, kind, r, false);
                }
                return if proof { (0, INF, Dep::NONE) } else { (INF, 0, Dep::NONE) };
            }
        };
        let or_node = kind != Kind::And;
        // 合駒の段階的な展開：玉方の手番では駒を動かす応手を先に並べ、合駒は未展開の一群
        // （pn=1, dn=1 の仮の子）として扱い、その群が選ばれたときに1手ずつ取り出す。
        // 群が残る間は pn≥1 なので詰みとは確定しない。
        let active = if !or_node && self.staged {
            children.sort_by_key(|c| matches!(c.kind, Kind::Syn(..)));
            children.iter().take_while(|c| !matches!(c.kind, Kind::Syn(..))).count().max(1)
        } else {
            children.len()
        };
        let on_path = !matches!(kind, Kind::Syn(..));
        let key = pos.key;
        if on_path {
            self.path.push(key);
        }
        let mut cv: Vec<(u64, u64, Dep)> = children[..active]
            .iter()
            .map(|c| {
                let u = self.apply(pos, c.step);
                let v = self.lookup(pos, c.kind, c.r);
                self.unapply(pos, u);
                v
            })
            .collect();
        let result;
        loop {
            let pending = cv.len() < children.len();
            let (mut pn, mut dn) = if or_node { (INF, 0u64) } else { (0u64, INF) };
            let mut best = 0usize;
            let mut second = INF;
            // 二重カウント対策（合流しやすい子は和ではなく最大で数える）：
            // 玉方の合駒、攻め方の駒を打つ王手と飛・角・歩の不成の王手。
            let mut merge_max = 0u64;
            let group = if pending { Some((1u64, 1u64, Dep::NONE)) } else { None };
            for (i, v) in cv.iter().chain(group.iter()).enumerate() {
                let merge = self.dc && (i >= cv.len() || self.merge_prone(pos, &children[i]));
                if or_node {
                    if merge {
                        merge_max = merge_max.max(v.1);
                    } else {
                        dn = (dn + v.1).min(INF);
                    }
                    if v.0 < pn {
                        second = pn;
                        pn = v.0;
                        best = i;
                    } else if v.0 < second {
                        second = v.0;
                    }
                } else {
                    if merge {
                        merge_max = merge_max.max(v.0);
                    } else {
                        pn = (pn + v.0).min(INF);
                    }
                    if v.1 < dn {
                        second = dn;
                        dn = v.1;
                        best = i;
                    } else if v.1 < second {
                        second = v.1;
                    }
                }
            }
            if or_node {
                dn = (dn + merge_max).min(INF);
            } else {
                pn = (pn + merge_max).min(INF);
            }
            if pn == 0 || dn == 0 || pn >= th_pn || dn >= th_dn || self.aborted.is_some() {
                if pn == 0 {
                    // 実際に詰ませた手数：攻め方側は詰む子の最小、玉方側は全ての子の最大
                    // 証明駒：攻め方側はその子の証明駒、玉方側は全ての子の証明駒の最大
                    let mut d = if or_node { u32::MAX } else { 0 };
                    let mut ph = 0u128;
                    for i in 0..cv.len() {
                        if cv[i].0 != 0 {
                            continue;
                        }
                        let (cd, cph) = self.child_proof(pos, r, children[i]);
                        if or_node {
                            if cd < d {
                                d = cd;
                                ph = cph;
                            }
                        } else {
                            d = d.max(cd);
                            ph = self.codec.max(ph, cph);
                        }
                    }
                    if !or_node {
                        ph = self.and_close(pos, ph);
                    }
                    self.record_proof(pos, kind, r, d.min(r), ph);
                    result = (pn, dn, Dep::NONE);
                } else if dn == 0 {
                    // 反証の依存：攻め方側は全ての子の依存の和、玉方側は詰まない子のうち依存の最も小さいもの。
                    // 自分自身への戻りは依存から除く。
                    let mut dep = if or_node {
                        cv.iter().fold(Dep::NONE, |d, v| d.union(v.2))
                    } else {
                        let i = (0..cv.len()).filter(|&i| cv[i].1 == 0).min_by_key(|&i| cv[i].2.size());
                        if let Some(i) = i {
                            if let Step::Play(m) = children[i].step {
                                self.note_escape(pos, m);
                            }
                        }
                        i.map(|i| cv[i].2).unwrap_or(Dep::OVER)
                    };
                    if on_path {
                        dep = dep.without(key);
                    }
                    self.record_disproof(pos, kind, r, dep);
                    result = (pn, dn, dep);
                } else {
                    self.tt.insert((Self::tt_key(pos, kind), r), (pn, dn));
                    result = (pn, dn, Dep::NONE);
                }
                break;
            }
            if pending && best == cv.len() {
                // 未展開の合駒の群が選ばれた：1手だけ取り出す
                let c = children[cv.len()];
                let u = self.apply(pos, c.step);
                let v = self.lookup(pos, c.kind, c.r);
                self.unapply(pos, u);
                cv.push(v);
                continue;
            }
            let grow = |x: u64| if x >= INF { INF } else { (x + x / 4).max(x + 1).min(INF) };
            let (bp, bd) = (cv[best].0, cv[best].1);
            let (cp, cd) = if or_node {
                (th_pn.min(grow(second)), (th_dn - dn).saturating_add(bd).min(INF))
            } else {
                ((th_pn - pn).saturating_add(bp).min(INF), th_dn.min(grow(second)))
            };
            let c = children[best];
            let u = self.apply(pos, c.step);
            cv[best] = self.mid(pos, c.kind, c.r, cp, cd);
            self.unapply(pos, u);
        }
        if on_path {
            self.path.pop();
        }
        result
    }

    /// 残り手数の少ない局面を深さ優先で解く。証明・経路に依存しない反証は記録する。
    fn dfs(&mut self, pos: &mut Position, kind: Kind, r: u32) -> Small {
        self.nodes += 1;
        let (pn0, dn0, dep0) = self.lookup(pos, kind, r);
        if pn0 == 0 {
            let (d, ph) = self.proof_info(pos, kind, r).unwrap_or((r, self.hand_now(pos)));
            return Small::Proven(d, ph);
        }
        if dn0 == 0 {
            return Small::Disproven(dep0);
        }
        if self.check_limits() {
            return Small::Unknown;
        }
        if kind == Kind::Or && r == 1 {
            match self.mate_in_one(pos) {
                Some(Some(ph)) => {
                    self.record_proof(pos, kind, r, 1, ph);
                    return Small::Proven(1, ph);
                }
                Some(None) => {
                    self.record(pos, kind, r, false);
                    return Small::Disproven(Dep::NONE);
                }
                None => {}
            }
        }
        let mut children = match self.children(pos, kind, r) {
            Ok(c) => c,
            Err(proof) => {
                if proof {
                    let ph = self.and_close(pos, 0);
                    self.record_proof(pos, kind, r, 0, ph);
                    return Small::Proven(0, ph);
                }
                self.record(pos, kind, r, false);
                return Small::Disproven(Dep::NONE);
            }
        };
        let or_node = kind != Kind::And;
        if !or_node {
            // 逃れが見つかりやすい順：駒を動かす手（玉の移動・駒取り）→ 合駒
            children.sort_by_key(|c| matches!(c.kind, Kind::Syn(..)));
        }
        let on_path = !matches!(kind, Kind::Syn(..));
        let key = pos.key;
        if on_path {
            self.path.push(key);
        }
        let mut dep = Dep::NONE;
        let mut result = None;
        let mut depth = 0u32;
        let mut acc = 0u128;
        for c in children {
            let u = self.apply(pos, c.step);
            let v = self.dfs(pos, c.kind, c.r);
            self.unapply(pos, u);
            match v {
                Small::Unknown => {
                    result = Some(Small::Unknown);
                    break;
                }
                Small::Proven(d, ph) if or_node => {
                    result = Some(Small::Proven(d + (r - c.r), self.lift(pos, c.step, ph)));
                    break;
                }
                Small::Disproven(d) if !or_node => {
                    if let Step::Play(m) = c.step {
                        self.note_escape(pos, m);
                    }
                    result = Some(Small::Disproven(d));
                    break;
                }
                Small::Disproven(d) => dep = dep.union(d),
                Small::Proven(d, ph) => {
                    depth = depth.max(d + (r - c.r));
                    acc = self.codec.max(acc, self.lift(pos, c.step, ph));
                }
            }
        }
        if on_path {
            self.path.pop();
        }
        let result = match result {
            Some(x) => x,
            None if or_node => Small::Disproven(dep),
            None => Small::Proven(depth, self.and_close(pos, acc)),
        };
        // 自分自身への戻りは依存から除く
        let result = match result {
            Small::Disproven(d) if on_path => Small::Disproven(d.without(key)),
            x => x,
        };
        match result {
            Small::Proven(d, ph) => self.record_proof(pos, kind, r, d, ph),
            Small::Disproven(d) => self.record_disproof(pos, kind, r, d),
            _ => {}
        }
        result
    }

    /// 攻め方の手番で1手詰めがあるか。Some(Some(証明駒))＝ある、Some(None)＝ない、
    /// None＝合駒（無駄合いの判定が必要）が残り、ここでは決められない。
    /// 手順上の局面へ戻る手は王手で玉方の手番になるため、攻め方の手番の手順上の局面とは重ならない。
    fn mate_in_one(&mut self, pos: &mut Position) -> Option<Option<u128>> {
        let ctx = self.ctx;
        let moves = pos.tsume_moves(ctx);
        let mut unknown = false;
        for m in moves {
            let u = pos.do_move(ctx, m);
            if self.path.contains(&pos.key) {
                // 手順上の局面へ戻る王手：経路に依存するため、この近道では決めない
                pos.undo_move(m, u);
                unknown = true;
                continue;
            }
            let class = if let Some(&c) = self.leaf.get(&pos.key) {
                c
            } else {
                let c = pos.reply_class(ctx);
                self.leaf.insert(pos.key, c);
                c
            };
            let child_ph = if class == 0 { self.and_close(pos, 0) } else { 0 };
            pos.undo_move(m, u);
            match class {
                0 => return Some(Some(self.lift(pos, Step::Play(m), child_ph))),
                1 if self.rule.excludes() => unknown = true,
                _ => {}
            }
        }
        if unknown { None } else { Some(None) }
    }

    /// pos（種類 kind）が r 手以内に詰むか（未確定なら探索する）。None は打ち切り。
    fn proven_within(&mut self, pos: &mut Position, kind: Kind, r: u32) -> Option<bool> {
        loop {
            let (pn, dn, _) = self.mid(pos, kind, r, INF, INF);
            if pn == 0 {
                return Some(true);
            }
            if dn == 0 {
                return Some(false);
            }
            if self.aborted.is_some() {
                return None;
            }
        }
    }

    /// 最短の残り手数（max 以下）。攻め方の手番は奇数、玉方の手番は偶数。
    fn min_len(&mut self, pos: &mut Position, max: u32) -> Option<u32> {
        let kind = if pos.side_to_move == Side::Attacker { Kind::Or } else { Kind::And };
        let mut r = if kind == Kind::And { 0 } else { 1 };
        while r <= max {
            if std::env::var_os("TSUME_DEBUG").is_some() && pos.key == self.root_key {
                eprintln!("[調査] {r}手以内を確認中：探索 {} 局面、{:.3} 秒", self.nodes, self.start.elapsed_seconds());
            }
            match self.proven_within(pos, kind, r) {
                Some(true) => return Some(r),
                Some(false) => {}
                None => return None,
            }
            r += 2;
        }
        None
    }

    /// 合流しやすい子か（二重カウント対策の対象）。
    fn merge_prone(&self, pos: &Position, c: &Child) -> bool {
        match (c.kind, c.step) {
            (Kind::Syn(..), _) => true,
            (Kind::And, Step::Play(m)) => {
                let id = self.ctx.kinds[m.kind as usize].id.as_str();
                match m.from {
                    // 持駒を打つ王手は、駒の種類や打つマスが違っても同じ局面に合流しやすい（全ての駒打ち）
                    None => true,
                    Some(from) => {
                        !m.promote
                            && matches!(id, "rook" | "bishop" | "pawn")
                            && matches!(pos.board[from as usize], Some(p) if !p.promoted)
                            && (crate::position::in_zone(Side::Attacker, from) || crate::position::in_zone(Side::Attacker, m.to))
                    }
                }
            }
            _ => false,
        }
    }

    /// 最初の確認（詰みを見つける探索）だけで使う設定を入れる／戻す。
    /// 合駒の段階展開・証明数の初期値の見積もり・二重カウント対策は、詰まないことの確認では
    /// 遅くなるため、最初の確認だけで使う。
    fn set_first_phase(&mut self, on: bool) {
        let env_on = |name: &str| std::env::var(name).map_or(true, |v| v != "0");
        if on {
            self.staged = env_on("TSUME_STAGED");
            self.init_pn = env_on("TSUME_INITPN");
            self.dc = env_on("TSUME_DC");
        } else {
            self.staged = std::env::var("TSUME_STAGED").map_or(false, |v| v == "1");
            self.init_pn = false;
            self.dc = std::env::var("TSUME_DC").map_or(false, |v| v == "2");
        }
    }

    /// 外からの中止を取り消して、探索を続けられる状態に戻す（記録はそのまま使える）。
    fn clear_cancel(&mut self) {
        if self.aborted.as_deref() == Some(CANCELLED) {
            self.aborted = None;
            self.next_limit_check = 0;
        }
    }

    /// 攻め方の手番の根で、大きい上限から詰みを示し、記録された実際の手数の2手前を次の上限にして
    /// 繰り返す。詰まないと分かった時点で、直前の手数が最短手数。
    /// 詰みを示すたびに候補の手順を知らせるので、厳密な確認の前に手順を表示できる。
    /// 下の上限の確認では、上の上限の証明の記録（実際の手数付き）がそのまま使えるため速い。
    fn shortest_from_above(&mut self, pos: &mut Position, max: u32) -> Option<u32> {
        let mut r = if max % 2 == 1 { max } else { max.saturating_sub(1) };
        let mut best: Option<u32> = None;
        // 最初の確認（詰みを見つける探索）だけ合駒の段階的な展開を使う。
        // 詰まないことを示す確認では遅くなるため、2回目以降は通常の展開に戻す。
        let staged_default = self.staged;
        self.staged = std::env::var("TSUME_STAGED").map_or(true, |v| v != "0");
        let init_default = self.init_pn;
        let dc_default = self.dc;
        self.dc = self.q_dc.unwrap_or_else(|| std::env::var("TSUME_DC").map_or(true, |v| v != "0"));
        self.init_pn = std::env::var("TSUME_INITPN").map_or(true, |v| v != "0");
        while r >= 1 {
            if std::env::var_os("TSUME_DEBUG").is_some() {
                eprintln!("[調査] {r}手以内を確認中：探索 {} 局面、{:.3} 秒", self.nodes, self.start.elapsed_seconds());
            }
            match self.proven_within(pos, Kind::Or, r) {
                Some(true) => {
                    let d0 = self.proof_depth(pos, Kind::Or, r).unwrap_or(r);
                    // 記録をたどり直すと、手数がさらに短く分かることがある（手順の長さと一致する値）
                    let (dl, line) = self.candidate_line(pos, d0);
                    let d = dl.min(d0);
                    best = Some(d);
                    let t = self.start.elapsed_seconds();
                    if let Some(f) = self.on_candidate.as_mut() {
                        f(d, &line, t);
                    }
                    self.upper = Some((d, line));
                    self.staged = staged_default;
                    self.init_pn = init_default;
                    self.dc = dc_default;
                    if d < 3 {
                        return best;
                    }
                    r = d - 2;
                }
                Some(false) => return best,
                None => return None,
            }
        }
        best
    }

    /// 証明の記録を末端からたどり直し、この局面を r 手以内に詰ませる手数を計算し直す。
    /// 記録の手数は上限の値で、子の局面にあとから短い記録ができても親の記録は古いままになるため、
    /// そのままたどると手数と手順の長さが合わなくなる。ここでは攻め方の手番は記録上最も短い王手、
    /// 玉方の手番は全ての応手の最大（合駒は合成の局面と同じく、取って返す仮の局面と実際に指す場合の短い方）を取る。
    /// 記録で詰みと分からない局面は None。結果と攻め方の選んだ手は memo に残す。
    fn refresh(&mut self, pos: &mut Position, kind: Kind, r: u32, memo: &mut HashMap<(Key, u32), Option<(u32, Option<Move>)>>) -> Option<u32> {
        let key = (Self::tt_key(pos, kind), r);
        if let Some(v) = memo.get(&key) {
            return v.map(|x| x.0);
        }
        // 再帰の途中で同じ局面に戻った場合に備えて、先に「不明」を入れておく
        memo.insert(key, None);
        let recorded = match self.proof_info(pos, kind, r) {
            Some((d, _)) => d,
            None => return None,
        };
        let ctx = self.ctx;
        let result: Option<(u32, Option<Move>)> = match kind {
            Kind::Or => {
                // 記録上最も短い王手を選び、その先をたどり直す
                let mut best: Option<(u32, Move)> = None;
                for m in pos.tsume_moves(ctx) {
                    let u = pos.do_move(ctx, m);
                    let d = self.proof_depth(pos, Kind::And, r.saturating_sub(1));
                    pos.undo_move(m, u);
                    if let Some(d) = d {
                        if r >= 1 && best.map_or(true, |(bd, _)| d < bd) {
                            best = Some((d, m));
                        }
                    }
                }
                match best {
                    Some((d0, m)) => {
                        let u = pos.do_move(ctx, m);
                        let d = self.refresh(pos, Kind::And, r - 1, memo).unwrap_or(d0);
                        pos.undo_move(m, u);
                        Some((d + 1, Some(m)))
                    }
                    None => Some((recorded, None)),
                }
            }
            Kind::And => {
                let moves = pos.tsume_moves(ctx);
                if moves.is_empty() {
                    Some((0, None))
                } else {
                    let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
                    let mut depth = 0u32;
                    let mut ok = true;
                    for m in moves {
                        let u = pos.do_move(ctx, m);
                        let d = if m.from.is_none() && block & (1u128 << m.to) != 0 {
                            self.refresh_interpose(pos, m, r, memo)
                        } else if r >= 1 {
                            self.refresh(pos, Kind::Or, r - 1, memo).map(|d| d + 1)
                        } else {
                            None
                        };
                        pos.undo_move(m, u);
                        match d {
                            Some(d) => depth = depth.max(d),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    Some((if ok { depth } else { recorded }, None))
                }
            }
            _ => Some((recorded, None)),
        };
        let result = result.map(|(d, m)| (d.min(recorded), m));
        memo.insert(key, result);
        result.map(|x| x.0)
    }

    /// 合駒 m を指した直後の局面で、その合駒の手数（取って返す仮の局面と、実際に指す場合の短い方）。
    fn refresh_interpose(&mut self, pos: &mut Position, m: Move, r: u32, memo: &mut HashMap<(Key, u32), Option<(u32, Option<Move>)>>) -> Option<u32> {
        let mut best: Option<u32> = None;
        for c in self.beyond_captures(pos, m.to) {
            let uu = self.apply(pos, Step::Virtual(c, m.kind));
            let d = self.refresh(pos, Kind::And, r, memo);
            self.unapply(pos, uu);
            if let Some(d) = d {
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
        if r >= 1 {
            if let Some(d) = self.refresh(pos, Kind::Or, r - 1, memo) {
                best = Some(best.map_or(d + 1, |b| b.min(d + 1)));
            }
        }
        best
    }

    /// 合駒 m を指した直後の局面で、無駄合い（取って返す仮の局面が r 手以内に詰む）か。
    fn interpose_useless(&mut self, pos: &mut Position, m: Move, r: u32, memo: &mut HashMap<(Key, u32), Option<(u32, Option<Move>)>>) -> bool {
        for c in self.beyond_captures(pos, m.to) {
            let uu = self.apply(pos, Step::Virtual(c, m.kind));
            let d = self.refresh(pos, Kind::And, r, memo);
            self.unapply(pos, uu);
            if d.is_some() {
                return true;
            }
        }
        false
    }

    /// 記録をたどり直した手数で候補の手順を作る（探索はしない）。返り値は（手数, 手順）。
    /// 攻め方はたどり直しで選んだ王手、玉方は無駄合いでない応手のうち最も長くかかる手を選ぶので、
    /// 手順の長さは返す手数と一致する（最後に玉方の応手が無駄合いだけになる場合は短くなる）。
    fn candidate_line(&mut self, root: &Position, bound: u32) -> (u32, Vec<Move>) {
        let ctx = self.ctx;
        let mut memo: HashMap<(Key, u32), Option<(u32, Option<Move>)>> = HashMap::default();
        let mut pos = root.clone();
        let root_kind = if pos.side_to_move == Side::Attacker { Kind::Or } else { Kind::And };
        let total = match self.refresh(&mut pos, root_kind, bound, &mut memo) {
            Some(d) => d,
            None => return (bound, Vec::new()),
        };
        let mut line = Vec::new();
        let mut rest = total;
        // 記録を引くときは、たどり直しのときと同じ手数の上限（bound から1手ずつ減らす値）を使う。
        // たどり直した手数 rest は記録の手数より短いことがある（無駄合いの基準 v3 では合駒の判定が変わるため
        // よく起きる）。rest で引き直すと記録が見つからず、手順が空になっていた（2026-12-02 修正）。
        let mut rb = bound;
        while rest > 0 && rb > 0 {
            if pos.side_to_move == Side::Attacker {
                let m = match memo.get(&(Self::tt_key(&pos, Kind::Or), rb)) {
                    Some(Some((_, Some(m)))) => *m,
                    _ => {
                        // 上限 rb でたどり直していない局面：ここで計算する
                        let _ = self.refresh(&mut pos, Kind::Or, rb, &mut memo);
                        match memo.get(&(Self::tt_key(&pos, Kind::Or), rb)) {
                            Some(Some((_, Some(m)))) => *m,
                            _ => break,
                        }
                    }
                };
                let d = {
                    let u = pos.do_move(ctx, m);
                    let d = self.refresh(&mut pos, Kind::And, rb - 1, &mut memo);
                    pos.undo_move(m, u);
                    d
                };
                pos.do_move(ctx, m);
                line.push(m);
                rb -= 1;
                rest = match d {
                    Some(d) => d,
                    None => break,
                };
            } else {
                let moves = pos.tsume_moves(ctx);
                let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
                let mut best: Option<(u32, Move)> = None;
                for m in moves {
                    let u = pos.do_move(ctx, m);
                    let is_block = m.from.is_none() && block & (1u128 << m.to) != 0;
                    let d = if is_block && self.interpose_useless(&mut pos, m, rb, &mut memo) {
                        None
                    } else if rb >= 1 {
                        self.refresh(&mut pos, Kind::Or, rb - 1, &mut memo)
                    } else {
                        None
                    };
                    pos.undo_move(m, u);
                    if let Some(d) = d {
                        if best.map_or(true, |(bd, _)| d > bd) {
                            best = Some((d, m));
                        }
                    }
                }
                match best {
                    Some((d, m)) => {
                        pos.do_move(ctx, m);
                        line.push(m);
                        rb -= 1;
                        rest = d;
                    }
                    None => break,
                }
            }
        }
        (total, line)
    }

    /// 玉方の手番の局面（残り r 手）で、持駒を打つ合駒 m が無駄合いか（基準 v2）。
    fn is_useless(&mut self, pos: &mut Position, m: Move, r: u32) -> bool {
        let ctx = self.ctx;
        let u = pos.do_move(ctx, m);
        let mut useless = false;
        for c in self.beyond_captures(pos, m.to) {
            let uu = self.apply(pos, Step::Virtual(c, m.kind));
            let ok = self.proven_within(pos, Kind::And, r) == Some(true);
            self.unapply(pos, uu);
            if ok {
                useless = true;
                break;
            }
        }
        pos.undo_move(m, u);
        useless
    }

    /// 最短手数 total が確定した局面 pos から、攻め方最短・玉方最長の手順を取り出す。
    /// 返り値は（手順, 最後が以下無駄合いか）。
    fn extract_line(&mut self, root: &Position, total: u32) -> (Vec<Move>, bool) {
        let ctx = self.ctx;
        let mut pos = root.clone();
        let mut line = Vec::new();
        let mut ends_with_mudaai = false;
        let mut rest = total;
        {
            loop {
                if self.aborted.is_some() {
                    break;
                }
                if pos.side_to_move == Side::Attacker {
                    // rest はこの局面の最短手数なので、rest-1 手以内に詰む王手が最短の手になる
                    // （それより短く詰む手があれば、この局面の最短手数が rest より短くなる）。
                    // 候補は成、駒取りの順に調べ、最初に見つかった手を選ぶ。
                    let mut moves = pos.tsume_moves(ctx);
                    moves.sort_by_key(|m| (!m.promote, pos.board[m.to as usize].is_none()));
                    let mut best: Option<(u32, Move)> = None;
                    for m in moves {
                        let u = pos.do_move(ctx, m);
                        let ok = self.proven_within(&mut pos, Kind::And, rest - 1);
                        pos.undo_move(m, u);
                        match ok {
                            Some(true) => {
                                best = Some((rest - 1, m));
                                break;
                            }
                            Some(false) => {}
                            None => break,
                        }
                    }
                    match best {
                        Some((l, m)) => {
                            pos.do_move(ctx, m);
                            line.push(m);
                            rest = l;
                        }
                        None => break,
                    }
                } else {
                    let all = pos.tsume_moves(ctx);
                    if all.is_empty() {
                        break;
                    }
                    let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
                    // 玉方は無駄合いでない応手のうち、最も長く逃れる手（同じなら先の手）
                    let mut best: Option<(u32, Move)> = None;
                    for m in all {
                        if m.from.is_none() && block & (1u128 << m.to) != 0 && self.is_useless(&mut pos, m, rest) {
                            continue;
                        }
                        // この局面は rest 手以内に詰むので、どの応手の後も rest-1 手以内に詰む。
                        // rest-3 手以内に詰まない応手は、ちょうど rest-1 手かかる最長の応手。
                        let longest = if rest >= 3 {
                            let u = pos.do_move(ctx, m);
                            let v = self.proven_within(&mut pos, Kind::Or, rest - 3);
                            pos.undo_move(m, u);
                            match v {
                                Some(v) => !v,
                                None => break,
                            }
                        } else {
                            true
                        };
                        if longest {
                            best = Some((rest - 1, m));
                            break;
                        }
                    }
                    match best {
                        Some((l, m)) => {
                            pos.do_move(ctx, m);
                            line.push(m);
                            rest = l;
                        }
                        None => {
                            // 応手が無駄合いだけ
                            ends_with_mudaai = true;
                            break;
                        }
                    }
                }
            }
        }
        (line, ends_with_mudaai)
    }

    /// 記録の表を、最初からある程度の大きさで用意する（大きくなるたびの作り直しを減らす）。
    /// 並列の分担ごとの探索（根の王手の数だけ作られる）では呼ばない。単一の探索（run・quality）の開始時だけ。
    /// 2026-12-01：詰みを見つける段階で、表の作り直しが約8%を占めていたため。
    fn reserve_tables(&mut self) {
        let n = env_num("TSUME_RESERVE", TABLE_RESERVE);
        self.mono.reserve(n);
        self.tt.reserve(n);
        self.leaf.reserve(n);
    }

    /// 最短手数と手順を求める。
    pub fn run(&mut self, root: &Position) -> LengthResult {
        let mut pos = root.clone();
        self.root_key = root.key;
        self.reserve_tables();
        let max = self.limits.max_plies;
        let total = if pos.side_to_move == Side::Attacker {
            self.shortest_from_above(&mut pos, max)
        } else {
            self.min_len(&mut pos, max)
        };
        if std::env::var_os("TSUME_DEBUG").is_some() {
            eprintln!("[調査] 手数の確定：{:?}、探索 {} 局面、{:.1} 秒", total, self.nodes, self.start.elapsed_seconds());
        }
        let (line, ends_with_mudaai) = match total {
            Some(t) => self.extract_line(&pos, t),
            None => (Vec::new(), false),
        };
        let ok = total.is_some() && self.aborted.is_none();
        // 確定した手数を、探索とは別に実装した検査で確かめる（探索の記録は手の順番のヒントにだけ使う）
        let check = match total {
            Some(t) if ok => {
                // 検査の時間枠は探索の上限と60秒の短い方（終わらなければ「独立した検査は未完了」と表示する）
                let budget = Some(self.limits.max_seconds.map_or(60.0, |m| m.min(60.0)));
                if std::env::var_os("TSUME_DEBUG").is_some() {
                    eprintln!("[調査] 検査の開始：探索 {} 局面、tt {} tent {} escapes {} leaf {} mono {}", self.nodes, self.tt.len(), self.tent.len(), self.escapes.len(), self.leaf.len(), self.mono_count);
                }
                let (ctx, rule, stop) = (self.ctx, self.rule, self.limits.stop.clone());
                self.escapes_base = self.escapes.clone();
                let c = crate::solver::lencheck::check_length(ctx, root, rule, t, Some(self), u64::MAX, budget, stop);
                self.escapes_base = HashMap::default();
                Some(c)
            }
            _ => None,
        };
        LengthResult {
            plies: if ok { total } else { None },
            line: if ok { line } else { Vec::new() },
            ends_with_mudaai,
            upper_bound: self.upper.as_ref().map(|(d, _)| *d),
            upper_line: self.upper.take().map(|(_, l)| l).unwrap_or_default(),
            reason: if ok {
                None
            } else {
                Some(self.aborted.clone().unwrap_or_else(|| format!("{max}手以内の詰みを確認できない")))
            },
            check,
            nodes: self.nodes,
            elapsed_seconds: self.start.elapsed_seconds(),
        }
    }
}

// ---------- 品質を優先した速い手順（ReturnMode=Quality） ----------

/// 品質を優先した速い手順の結果。最短・最長は時間内に確かめた範囲だけで、保証はしない。
#[derive(Clone, Debug)]
pub struct QualityResult {
    /// 返す手順の手数（時間内の確認で縮められた上限）。None は詰みが見つからない・打ち切り。
    pub plies: Option<u32>,
    /// 返す手順（攻め方は確かめた範囲で最短、玉方は確かめた範囲で最も長く逃れる応手）。
    pub line: Vec<Move>,
    /// 最初に見つけた詰みの（手数, 経過秒）。
    pub first: Option<(u32, f64)>,
    /// 時間の枠を過ぎ、残りを小さな枠で仕上げたか。
    pub cut_short: bool,
    /// 手順が得られなかった理由。
    pub reason: Option<String>,
    pub nodes: u64,
    pub elapsed_seconds: f64,
}

/// 磨き上げの1回の確認（ある局面が r 手以内に詰むか）の探索局面数の上限（既定、TSUME_Q_NODES で変更可）。
const Q_PROBE_NODES: u64 = 20_000;
/// 磨き上げの時間の枠：最初の詰みまでの時間 × Q_FACTOR ＋ Q_BASE 秒（TSUME_Q_FACTOR・TSUME_Q_BASE で変更可）。
/// 乱数局面150（5〜15手詰）で Verified の手順と比べ、×3＋0.3秒では一致138・長い1、×6＋0.6秒では
/// 一致139・長い0（時間の合計は約1割増）。ただし報告問題は ×6 で 1.7秒 → 4.1秒（根の「2手短くは
/// 詰まない」確認に時間を使い切る）になるため ×3＋0.3秒にした（2026-11-28）。
/// 探索の高速化（2026-12-01）の後、固定分が最初の詰みの時間より大きくなったので見直した（2026-12-02、乱数150）：
/// ×3＋0.3秒 一致138・長い0、×3＋0.1秒 一致136・長い3（時間の合計 −20%）、×2＋0.1秒 一致134・長い3。
/// 報告問題・作品検証用の問題はいずれも Verified と同じ21手。報告問題 1.05秒 → 0.79秒になる ×3＋0.1秒 にした。
/// 2026-12-05：秒で決めると PC の混み具合で手順が変わるため、枠を探索局面数で決めるようにした
/// （最初の詰みまでの局面数 × Q_FACTOR ＋ Q_BASE_NODES。TSUME_Q_FACTOR・TSUME_Q_BASE_NODES で変更可）。
/// 局面数の枠で比べ直した（乱数150、2026-12-05）：×3・縮め直し256倍 一致136・長い3、×2 一致133・長い5、
/// ×1.5 一致132・長い7、×3・16倍 一致137・長い3、×2・16倍 一致135・長い5。×2・16倍は ×3 より
/// 43手の問題で局面数 −30%、報告問題で −23%（手数は同じ）。ただし ×2 では報告問題の2手目が最善の
/// △1三歩打 でなく △1三香打 になり（基準 v2・v3 とも）、×2.5・16倍でも基準 v3 で同じだった。両方で正しいのは
/// ×3 だけなので、×3・16倍にした（43手の問題で局面数 −6%、利用者の判断）。
const Q_FACTOR: f64 = 3.0;
const Q_BASE_NODES: u64 = 100_000;
/// 時間の枠のうち、根の手数を縮める確認に使ってよい割合（残りは手順の磨き上げ。TSUME_Q_ROOT_SHARE で変更可）。
const Q_ROOT_SHARE: f64 = 0.6;
/// 根の手数と、選ぼうとする玉方の応手を縮め直すときの枠の最大（通常の枠の何倍か。TSUME_Q_REFINE で変更可）。
const Q_REFINE: u64 = 16;
/// 手順を作るのに欠かせない確認（probe_must）で枠を広げる最大（通常の枠の何倍か）。
const Q_MUST_MAX: u64 = 256 * 8;
/// 探索局面数の上限で止まったときの理由（check_limits と同じ文字列）。
const NODE_LIMIT_REASON: &str = "探索局面数の上限に到達";

fn env_num<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

impl<'a> LengthSearch<'a> {
    /// 探索局面数の枠（nodes）の中で f を実行する。枠で止まっただけなら打ち切りの状態を戻す
    /// （外からの中止・時間上限・メモリ上限で止まった場合はそのまま残す）。
    fn within_nodes<T>(&mut self, nodes: u64, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = self.limits.max_nodes;
        self.limits.max_nodes = self.nodes.saturating_add(nodes).min(saved);
        self.next_limit_check = 0;
        let v = f(self);
        self.limits.max_nodes = saved;
        if self.aborted.as_deref() == Some(NODE_LIMIT_REASON) && self.nodes < saved {
            self.aborted = None;
        }
        self.next_limit_check = 0;
        v
    }

    /// 枠の中で「r 手以内に詰むか」を調べる。分からなければ None。
    fn probe(&mut self, pos: &mut Position, kind: Kind, r: u32, nodes: u64) -> Option<bool> {
        self.probe_capped(pos, kind, r, nodes, true)
    }

    /// 手順を作るのに欠かせない確認（記録に証明があるはずの局面）。枠で分からなければ、時間の枠に
    /// かかわらず枠を8倍ずつ（Q_MUST_MAX 倍まで）広げて確かめ直す。
    fn probe_must(&mut self, pos: &mut Position, kind: Kind, r: u32, nodes: u64) -> Option<bool> {
        let mut b = nodes;
        loop {
            let v = self.probe_capped(pos, kind, r, b, false);
            if v.is_some() || self.aborted.is_some() || b >= nodes.saturating_mul(Q_MUST_MAX) {
                return v;
            }
            b = b.saturating_mul(8);
        }
    }

    /// capped が true なら、局面数の枠を時間の枠の残りで調べられる量までに抑える。
    fn probe_capped(&mut self, pos: &mut Position, kind: Kind, r: u32, nodes: u64, capped: bool) -> Option<bool> {
        if self.aborted.is_some() {
            return None;
        }
        // 枠の残りの局面数を上限にする。大きく広げた枠の確認1回が、枠を大きく越えて走り続けないようにする。
        let mut nodes = nodes;
        if capped && self.q_deadline.is_finite() {
            let room = (self.q_deadline - self.q_now()).max(0.0) as u64;
            nodes = nodes.min(room.max(500));
        }
        self.within_nodes(nodes, |me| me.proven_within(pos, kind, r))
    }

    /// 枠の中で、攻め方の手番の局面の詰む手数の上限 r を2手ずつ縮める（確かめられた範囲で）。
    fn shrink(&mut self, pos: &mut Position, r: u32, nodes: u64) -> u32 {
        self.shrink_settled(pos, r, nodes).0
    }

    /// shrink と同じ。返り値の bool は、これ以上縮まないと確定したか（r-2 手以内に詰まないと分かった、
    /// または r が3未満）。false は枠で打ち切って分からなかった。
    fn shrink_settled(&mut self, pos: &mut Position, mut r: u32, nodes: u64) -> (u32, bool) {
        loop {
            if r < 3 {
                return (r, true);
            }
            match self.probe(pos, Kind::Or, r - 2, nodes) {
                Some(true) => r -= 2,
                Some(false) => return (r, true),
                None => return (r, false),
            }
        }
    }

    /// 品質優先の枠と比べる現在の量（それまでの探索局面数の合計）。
    fn q_now(&self) -> f64 {
        self.nodes as f64
    }

    /// 品質を優先した速い手順を求める（攻め方の手番の局面だけ）。
    /// 1) 通常の最初の確認で詰みを見つける。2) 時間の枠の中で、根の手数を2手ずつ縮める。
    /// 3) 手順に沿って、攻め方は確かめた範囲で最短の王手、玉方は各応手の手数を縮めて確かめ、
    ///    最も長く逃れる応手（同じなら手の生成順で先の手。Verified の手順の取り出しと同じ決まり）を選ぶ。
    /// 詰みの確認は速く、詰まないことの確認は重いので、枠で止まった確認は「縮められなかった」と扱う。
    /// そのため返す手順は詰む手順だが、最短・最長は保証しない。
    pub fn quality(&mut self, root: &Position) -> QualityResult {
        let mut pos = root.clone();
        self.root_key = root.key;
        self.reserve_tables();
        let nodes = env_num("TSUME_Q_NODES", Q_PROBE_NODES);
        let factor = env_num("TSUME_Q_FACTOR", Q_FACTOR);
        let base = env_num("TSUME_Q_BASE_NODES", Q_BASE_NODES) as f64;
        let mut out = QualityResult { plies: None, line: Vec::new(), first: None, cut_short: false, reason: None, nodes: 0, elapsed_seconds: 0.0 };
        if pos.side_to_move != Side::Attacker {
            out.reason = Some("玉方の手番の局面は対象外".into());
            return out;
        }
        // 1. 最初の詰み（shortest_from_above の最初の確認と同じ設定）
        let defaults = (self.staged, self.init_pn, self.dc);
        self.staged = std::env::var("TSUME_STAGED").map_or(true, |v| v != "0");
        self.dc = self.q_dc.unwrap_or_else(|| std::env::var("TSUME_DC").map_or(true, |v| v != "0"));
        self.init_pn = std::env::var("TSUME_INITPN").map_or(true, |v| v != "0");
        let max = self.limits.max_plies;
        let r = if max % 2 == 1 { max } else { max.saturating_sub(1) };
        let found = self.proven_within(&mut pos, Kind::Or, r);
        let mut d = match found {
            Some(true) => {
                let d0 = self.proof_depth(&pos, Kind::Or, r).unwrap_or(r);
                let (dl, line) = self.candidate_line(&pos, d0);
                let d = dl.min(d0);
                let t = self.start.elapsed_seconds();
                out.first = Some((d, t));
                if let Some(f) = self.on_candidate.as_mut() {
                    f(d, &line, t);
                }
                self.upper = Some((d, line));
                d
            }
            Some(false) => {
                out.reason = Some(format!("{max}手以内の詰みを確認できない"));
                0
            }
            None => {
                out.reason = self.aborted.clone();
                0
            }
        };
        (self.staged, self.init_pn, self.dc) = defaults;
        if d > 0 {
            // 枠は最初の詰みまでの探索局面数 × factor ＋ base（局面数）
            let t_first = self.q_now();
            let deadline = t_first * factor + base;
            self.q_deadline = deadline;
            // 2. 根の手数を縮める（根は手順全体の手数を決めるので、枠を4倍ずつ Q_REFINE 倍まで広げる）。
            // 根の確認は時間の枠の Q_ROOT_SHARE までに抑え、残りを必ず手順の磨き上げに回す。最初の詰みが
            // すでに最短だと根の確認は「2手短くは詰まない」ことの確認になり、枠を使い切ってしまう。すると
            // 磨き上げで合駒の見積もりを縮め直せず、有効な合駒を無駄合いと誤って外すことがあった（2026-12-02）。
            let root_deadline = t_first + (deadline - t_first) * env_num("TSUME_Q_ROOT_SHARE", Q_ROOT_SHARE);
            self.q_deadline = root_deadline;
            let mut b = nodes;
            while d >= 3 && self.q_now() < root_deadline && self.aborted.is_none() {
                let (d2, settled) = self.shrink_settled(&mut pos, d, b);
                let shrunk = d2 < d;
                d = d2;
                if settled {
                    // これ以上縮まないと確定した
                    break;
                }
                if !shrunk {
                    // 枠で打ち切った：枠を広げてやり直す
                    if b >= nodes.saturating_mul(env_num("TSUME_Q_REFINE", Q_REFINE)) {
                        break;
                    }
                    b = b.saturating_mul(4);
                }
            }
            self.q_deadline = deadline;
            if std::env::var_os("TSUME_Q_DEBUG").is_some() {
                eprintln!("[品質] 根の縮め終わり：{d}手、{:.3} 秒、{} 局面（枠 {deadline:.0} 局面）", self.start.elapsed_seconds(), self.nodes);
            }
            // 3. 手順の磨き上げ
            match self.polish(&pos, d, deadline, nodes) {
                Some((line, cut)) => {
                    out.plies = Some(line.len() as u32);
                    out.line = line;
                    out.cut_short = cut;
                }
                None => {
                    // 磨き上げが中止などで終わらなかった：記録から作った候補の手順を返す
                    if let Some((u, l)) = self.upper.clone() {
                        out.plies = Some(u);
                        out.line = l;
                        out.cut_short = true;
                    }
                    if out.reason.is_none() {
                        out.reason = self.aborted.clone();
                    }
                }
            }
        }
        self.q_deadline = f64::INFINITY;
        out.nodes = self.nodes;
        out.elapsed_seconds = self.start.elapsed_seconds();
        out
    }

    /// 応手 m の見積もり e を、枠を4倍ずつ（最大 Q_REFINE 倍）広げて縮め直す（縮まないと確定したら止める）。
    fn refine_reply(&mut self, pos: &mut Position, m: Move, e: u32, budget: u64, deadline: f64, ply: usize) -> u32 {
        let u = pos.do_move(self.ctx, m);
        let mut b = budget;
        let mut e2 = e;
        while b < budget.saturating_mul(env_num("TSUME_Q_REFINE", Q_REFINE)) && e2 == e && self.q_now() < deadline {
            b = b.saturating_mul(4);
            let (x, settled) = self.shrink_settled(pos, e, b);
            e2 = x;
            if settled {
                break;
            }
        }
        pos.undo_move(m, u);
        if std::env::var_os("TSUME_Q_DEBUG").is_some() {
            eprintln!("[品質] {}手目 縮め直し {:?}：{e} → {e2}（枠 {b}）", ply + 1, m);
        }
        e2
    }

    /// まだ見積もっていない玉方の応手（all[*next..]）を全て見積もって est に加える。
    #[allow(clippy::too_many_arguments)]
    fn estimate_remaining(&mut self, pos: &mut Position, all: &[Move], next: &mut usize, block: u128, rest: u32, budget: u64, ply: usize, est: &mut Vec<(u32, Move, bool)>) {
        while *next < all.len() {
            let m = all[*next];
            *next += 1;
            let is_block = m.from.is_none() && block & (1u128 << m.to) != 0;
            let e = self.estimate_reply(pos, m, rest, budget, ply);
            if self.aborted.is_some() {
                return;
            }
            est.push((e, m, is_block));
        }
    }

    /// 玉方の手番の局面（残り rest 手以内に詰む）で、応手 m の後に詰む手数を枠の中で縮めて見積もる。
    fn estimate_reply(&mut self, pos: &mut Position, m: Move, rest: u32, budget: u64, ply: usize) -> u32 {
        let u = pos.do_move(self.ctx, m);
        let e = self.shrink(pos, rest - 1, budget);
        pos.undo_move(m, u);
        if std::env::var_os("TSUME_Q_DEBUG").is_some() {
            eprintln!("[品質] {}手目 残り{rest} 応手 {:?} → {e}", ply + 1, m);
        }
        e
    }

    /// 根（攻め方の手番、total 手以内に詰むことが分かっている）から手順を作る。None は中止など。
    /// 返り値の bool は、時間の枠を過ぎて残りを小さな枠で仕上げたか。
    fn polish(&mut self, root: &Position, total: u32, deadline: f64, nodes: u64) -> Option<(Vec<Move>, bool)> {
        let ctx = self.ctx;
        let mut pos = root.clone();
        let mut line = Vec::new();
        let mut rest = total;
        let mut cut = false;
        loop {
            if self.aborted.is_some() {
                return None;
            }
            // 枠を過ぎたら、残りは小さな枠で仕上げる（記録にある証明はそのまま使えるので詰む手順は作れる）
            let budget = if self.q_now() >= deadline {
                cut = true;
                (nodes / 20).max(500)
            } else {
                nodes
            };
            if pos.side_to_move == Side::Attacker {
                if rest == 0 {
                    return None;
                }
                // 手数はここでは縮めない：根は quality で縮め済み、それ以外は直前の玉方の応手の見積もりで
                // 「2手短くは詰まない」と確かめてある（同じ確認の繰り返しを省く）。
                // rest-1 手以内に詰む王手（成、駒取りの順。Verified の手順の取り出しと同じ）
                let mut moves = pos.tsume_moves(ctx);
                moves.sort_by_key(|m| (!m.promote, pos.board[m.to as usize].is_none()));
                let mut pick = None;
                for pass in 0..2 {
                    for &m in &moves {
                        let u = pos.do_move(ctx, m);
                        let v = if pass == 0 {
                            self.probe(&mut pos, Kind::And, rest - 1, budget)
                        } else {
                            // 通常の枠では見つからなかった：この局面は rest 手以内に詰むと分かっているので、
                            // どれかの王手は rest-1 手以内に詰む。枠を広げて確かめ直す。
                            self.probe_must(&mut pos, Kind::And, rest - 1, budget)
                        };
                        pos.undo_move(m, u);
                        if v == Some(true) {
                            pick = Some(m);
                            break;
                        }
                        if self.aborted.is_some() {
                            return None;
                        }
                    }
                    if pick.is_some() {
                        break;
                    }
                }
                if pick.is_none() && std::env::var_os("TSUME_Q_DEBUG").is_some() {
                    eprintln!("[品質] {}手目 残り{rest}：{}手以内に詰む王手を確かめられない", line.len() + 1, rest - 1);
                }
                let m = pick?;
                pos.do_move(ctx, m);
                line.push(m);
                rest -= 1;
            } else {
                let all = pos.tsume_moves(ctx);
                if all.is_empty() {
                    return Some((line, cut));
                }
                if rest == 0 {
                    // 直前の王手は「0手以内に詰む」と確かめてあるので、残る応手は無駄合いだけ（以下無駄合い）
                    return Some((line, cut));
                }
                let block = if self.rule.excludes() { pos.check_block_mask(ctx) } else { 0 };
                // 応手を手の生成順に、詰む手数を枠の中で縮めて見積もる。残り手数いっぱい（rest-1）で無駄合いで
                // ない応手が見つかれば、それより長い応手はなく、同じ長さなら先の手を選ぶ決まりなので、
                // 残りの応手は必要になる（その応手の見積もりが縮め直しで縮む）まで見積もらない。
                let mut est: Vec<(u32, Move, bool)> = Vec::new();
                let mut next = 0usize;
                while next < all.len() {
                    let m = all[next];
                    next += 1;
                    let is_block = m.from.is_none() && block & (1u128 << m.to) != 0;
                    let e = self.estimate_reply(&mut pos, m, rest, budget, line.len());
                    if self.aborted.is_some() {
                        return None;
                    }
                    est.push((e, m, is_block));
                    if e == rest - 1 && !(is_block && self.within_nodes(budget, |me| me.is_useless(&mut pos, m, rest))) {
                        break;
                    }
                }
                // 長い順（同じなら手の生成順で先の手）に見て、無駄合いでない最初の応手を選ぶ。
                // 無駄合いの判定（基準 v2）は、その応手を選んだときの手数（見積もり＋1）で行う。
                // 上限の rest で判定すると、本当は有効な合駒まで無駄合いと判定してしまう。
                // 選ぼうとする応手の見積もりが大きすぎる（枠が足りず縮められなかった）と、実際はすぐ詰む応手を
                // 選んでしまう。そこで選ぶ前に、その応手だけ枠を4倍ずつ（最大 Q_REFINE 倍）広げて縮め直し、
                // 縮んだら並べ直して選び直す。縮まなければその応手に決める。
                let mut best: Option<(u32, Move)> = None;
                let mut refined: Vec<Move> = Vec::new();
                loop {
                    est.sort_by(|a, b| b.0.cmp(&a.0));
                    let Some(&(e0, m0, is_block0)) = est.first() else { break };
                    // 合駒は、見積もり（上限）が大きすぎると「その手数以内に詰む」が成り立ちやすく、有効な合駒まで
                    // 無駄合いと判定してしまう（基準 v3 の報告問題で、有効な歩合を外して15手の手順を返した。2026-12-02）。
                    // そこで合駒は、先に見積もりを縮め直してから無駄合いかを判定する。
                    if is_block0 && !refined.contains(&m0) && e0 >= 3 && self.q_now() < deadline {
                        refined.push(m0);
                        let e2 = self.refine_reply(&mut pos, m0, e0, budget, deadline, line.len());
                        if self.aborted.is_some() {
                            return None;
                        }
                        est[0].0 = e2;
                        if e2 < e0 {
                            self.estimate_remaining(&mut pos, &all, &mut next, block, rest, budget, line.len(), &mut est);
                            if self.aborted.is_some() {
                                return None;
                            }
                        }
                        continue;
                    }
                    if is_block0 && self.within_nodes(budget, |me| me.is_useless(&mut pos, m0, e0 + 1)) {
                        est.remove(0);
                        if self.aborted.is_some() {
                            return None;
                        }
                        continue;
                    }
                    if self.aborted.is_some() {
                        return None;
                    }
                    let i = 0usize;
                    let (e, m, _) = est[i];
                    // 見積もりは「この局面が rest 手以内に詰むので、応手の後は rest-1 手以内に詰む」ことを前提にしている。
                    // 合駒は、探索では無駄合い（取って返す仮の局面）の側で詰みを示していることがあり、無駄合いの判定が
                    // 枠で打ち切られると、実際に合駒をした局面の詰みは確かめられていない。そこで選ぶ前に確かめ、
                    // 確かめられない応手は選ばない（以下無駄合いとして扱う）。
                    let proven = {
                        let u = pos.do_move(ctx, m);
                        let v = self.probe_must(&mut pos, Kind::Or, e, budget);
                        pos.undo_move(m, u);
                        v == Some(true)
                    };
                    if self.aborted.is_some() {
                        return None;
                    }
                    if !proven {
                        if std::env::var_os("TSUME_Q_DEBUG").is_some() {
                            eprintln!("[品質] {}手目 {:?} の後の詰みを確かめられないので選ばない", line.len() + 1, m);
                        }
                        est.remove(i);
                        continue;
                    }
                    if refined.contains(&m) || e < 3 || self.q_now() >= deadline {
                        best = Some((e, m));
                        break;
                    }
                    refined.push(m);
                    let e2 = self.refine_reply(&mut pos, m, e, budget, deadline, line.len());
                    if self.aborted.is_some() {
                        return None;
                    }
                    est[i].0 = e2;
                    if e2 == e {
                        best = Some((e, m));
                        break;
                    }
                    // 縮んだ：見積もっていない応手が残っていれば、全て見積もってから選び直す
                    self.estimate_remaining(&mut pos, &all, &mut next, block, rest, budget, line.len(), &mut est);
                    if self.aborted.is_some() {
                        return None;
                    }
                    // 縮んだ：もう一度縮め直せるように印を外して並べ直す
                    refined.retain(|&x| x != m);
                }
                match best {
                    Some((e, m)) => {
                        pos.do_move(ctx, m);
                        line.push(m);
                        rest = e;
                    }
                    // 応手が無駄合いだけ
                    None => return Some((line, cut)),
                }
            }
        }
    }
}

// ---------- 作品検証（solver::work）から使う操作 ----------
impl<'a> LengthSearch<'a> {
    /// 局面 pos（手番に応じて攻め方／玉方）が r 手以内に詰むか。None は上限での打ち切り。
    pub(crate) fn mates_within(&mut self, pos: &mut Position, r: u32) -> Option<bool> {
        let kind = if pos.side_to_move == Side::Attacker { Kind::Or } else { Kind::And };
        self.proven_within(pos, kind, r)
    }

    /// 玉方の手番の局面 pos で、応手 m が合駒（無駄合いの判定の対象）か。無駄合い込みの規則では常に false。
    pub(crate) fn is_interpose(&self, pos: &Position, m: Move) -> bool {
        self.rule.excludes() && m.from.is_none() && pos.check_block_mask(self.ctx) & (1u128 << m.to) != 0
    }

    /// 玉方の手番の局面（残り r 手）で、合駒 m が無駄合いか（基準 v2）。
    pub(crate) fn useless_interpose(&mut self, pos: &mut Position, m: Move, r: u32) -> bool {
        self.is_useless(pos, m, r)
    }

    /// 最短手数 total が確定している局面から、攻め方最短・玉方最長の手順（と以下無駄合いか）。
    pub(crate) fn line_from(&mut self, pos: &Position, total: u32) -> (Vec<Move>, bool) {
        self.extract_line(pos, total)
    }

    /// 局面の最短手数（max 以下）。None は max 以内に詰まないか、打ち切り（aborted で区別する）。
    pub(crate) fn exact_len(&mut self, pos: &mut Position, max: u32) -> Option<u32> {
        self.min_len(pos, max)
    }

    /// 打ち切りの理由（打ち切られていなければ None）。
    pub(crate) fn abort_reason(&self) -> Option<String> {
        self.aborted.clone()
    }
}

// ---------- 独立した検査（solver::lencheck）へのヒント ----------

/// 証明書（詰む王手・逃れの応手・合駒の先の詰み）を1局面求めるときの探索局面数の上限（初回）。
const CERT_BUDGET: u64 = 20_000;
/// 同じく上限の最大（上限で打ち切られたら10倍ずつここまで広げる）。
const CERT_BUDGET_MAX: u64 = 2_000_000;

impl<'a> crate::solver::lencheck::Hints for LengthSearch<'a> {
    fn attack_hint(&mut self, pos: &mut Position, r: u32) -> Option<Move> {
        if r == 0 {
            return None;
        }
        let ctx = self.ctx;
        let mut best: Option<(u32, Move)> = None;
        for m in pos.tsume_moves(ctx) {
            let u = pos.do_move(ctx, m);
            let d = self.proof_depth(pos, Kind::And, r - 1);
            pos.undo_move(m, u);
            if let Some(d) = d {
                if best.map_or(true, |(bd, _)| d < bd) {
                    best = Some((d, m));
                }
            }
        }
        best.map(|(_, m)| m)
    }

    fn escape_hint(&mut self, pos: &mut Position, r: u32) -> Option<Move> {
        if r == 0 {
            return None;
        }
        let ctx = self.ctx;
        for m in pos.tsume_moves(ctx) {
            let u = pos.do_move(ctx, m);
            let (_, dn, _) = self.lookup(pos, Kind::Or, r - 1);
            pos.undo_move(m, u);
            if dn == 0 {
                return Some(m);
            }
        }
        // 記録上は分からない：探索で逃れた応手の記録（持駒・手数を区別しない）を使う。
        // 整理で消えていれば、検査の開始時の写しを使う
        let k = Self::mono_key(pos, Kind::And);
        self.escapes.get(&k).or_else(|| self.escapes_base.get(&k)).and_then(|l| l.last().copied())
    }

    fn proven(&mut self, pos: &mut Position, r: u32, search: bool) -> bool {
        let kind = if pos.side_to_move == Side::Attacker { Kind::Or } else { Kind::And };
        if self.proof_depth(pos, kind, r).is_some() {
            return true;
        }
        search && self.budgeted(|me| me.proven_within(pos, kind, r).map(Some)) == Some(Some(true))
    }

    fn escape_certificate(&mut self, pos: &mut Position, r: u32) -> Option<Move> {
        // 記録から分からない局面：駒を動かす応手（合駒以外）ごとに、r-1 手以内に詰まないかをその場で探索する。
        self.certificate(pos, r, false)
    }

    fn attack_certificate(&mut self, pos: &mut Position, r: u32) -> Option<Move> {
        // 記録から分からない局面：王手ごとに、r-1 手以内に詰むかをその場で探索する。
        self.certificate(pos, r, true)
    }
}

impl<'a> LengthSearch<'a> {
    /// 証明書を探索して求める：attack なら r-1 手以内に詰む王手、そうでなければ r-1 手以内に
    /// 詰まない応手（合駒以外）。探索局面数の上限を設け、手数の検証の時間上限・中止の旗とは切り離す
    /// （検査器の時間枠で打ち切る）。
    fn certificate(&mut self, pos: &mut Position, r: u32, attack: bool) -> Option<Move> {
        let ctx = self.ctx;
        let child = if attack { Kind::And } else { Kind::Or };
        self.budgeted(|me| {
            for m in pos.tsume_moves(ctx) {
                if !attack && me.is_interpose(pos, m) {
                    continue;
                }
                let u = pos.do_move(ctx, m);
                let v = me.proven_within(pos, child, r - 1);
                pos.undo_move(m, u);
                if v == Some(attack) {
                    return Some(Some(m));
                }
                if v.is_none() {
                    return None; // 上限で打ち切り
                }
            }
            Some(None)
        })
        .flatten()
    }

    /// 証明書用の探索を、探索局面数の上限の中で行う。f が None（上限で打ち切り）を返したら、上限を
    /// 10倍ずつ CERT_BUDGET_MAX まで広げてやり直す（記録は残るので前の分は無駄にならない）。
    /// 手数の検証の時間上限・中止の旗・打ち切りの状態とは切り離し、終わったら元に戻す
    /// （検査器の時間枠で打ち切る）。
    fn budgeted<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> Option<T> {
        let saved = (self.limits.max_nodes, self.limits.max_seconds, self.aborted.take(), self.cancel.take());
        self.limits.max_seconds = None;
        let mut budget = CERT_BUDGET;
        let v = loop {
            self.limits.max_nodes = self.nodes.saturating_add(budget);
            self.next_limit_check = 0;
            self.aborted = None;
            let v = f(self);
            if v.is_some() || budget >= CERT_BUDGET_MAX {
                break v;
            }
            budget *= 10;
        };
        self.limits.max_nodes = saved.0;
        self.limits.max_seconds = saved.1;
        self.aborted = saved.2;
        self.cancel = saved.3;
        self.next_limit_check = 0;
        v
    }
}

// ---------- 並列化（根の王手ごとに分担） ----------

/// 根の王手1つ分の担当。王手の後の局面と、その局面専用の探索（記録は確認をまたいで使う）。
struct RootSlot<'a> {
    m: Move,
    pos: Position,
    search: LengthSearch<'a>,
}

/// 1回の確認（根が r 手以内に詰むか）の結果。
enum RootQuery {
    /// 詰む。（担当の番号, 王手の後の局面の実際の手数）
    Proven(usize, u32),
    /// 詰まない（全ての王手で r-1 手以内に詰まない）
    Disproven,
    /// 時間・メモリ・局面数の上限で打ち切り（理由）
    Aborted(String),
}

/// 根の各王手について「r-1 手以内に詰むか」を並列に調べる。
/// どれか1つが詰めば根は詰み（他は中止）、全て詰まなければ根は詰まない。
/// first は最初の確認（詰みを見つける探索）か。
fn root_query(
    slots: &[std::sync::Mutex<RootSlot<'_>>],
    r: u32,
    threads: usize,
    first: bool,
    global: &std::sync::atomic::AtomicBool,
    budget: Option<f64>,
) -> RootQuery {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    let next = AtomicUsize::new(0);
    let cancel = Arc::new(AtomicBool::new(global.load(Ordering::Relaxed)));
    let done = AtomicBool::new(false);
    // 各担当の結果：Some(Some(d)) 詰み、Some(None) 詰まない、None 未決着
    let results: Vec<std::sync::Mutex<Option<Option<u32>>>> = (0..slots.len()).map(|_| std::sync::Mutex::new(None)).collect();
    let abort_reason: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    std::thread::scope(|sc| {
        // 全体の中止（単一スレッドの確定が先に終わった）を、この確認の中止の旗へ伝える
        {
            let (cancel, done) = (&cancel, &done);
            sc.spawn(move || {
                let t0 = std::time::Instant::now();
                while !done.load(Ordering::Relaxed) {
                    let over = budget.map_or(false, |b| t0.elapsed().as_secs_f64() > b);
                    if global.load(Ordering::Relaxed) || over {
                        cancel.store(true, Ordering::Relaxed);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            });
        }
        let workers: Vec<_> = (0..threads.min(slots.len()).max(1)).map(|_| {
            let (next, cancel, results, abort_reason) = (&next, &cancel, &results, &abort_reason);
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn_scoped(sc, move || {
                    // スレッドの終わりに小さなメモリの使い回しの一覧を返す（確認のたびにスレッドを作るため）
                    let _release = ThreadEnd;
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= slots.len() || cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let mut g = slots[i].lock().unwrap();
                        let slot = &mut *g;
                        slot.search.cancel = Some(cancel.clone());
                        slot.search.set_first_phase(first);
                        let v = if r >= 1 { slot.search.proven_within(&mut slot.pos, Kind::And, r - 1) } else { Some(false) };
                        slot.search.set_first_phase(false);
                        match v {
                            Some(true) => {
                                let d = slot.search.proof_depth(&slot.pos, Kind::And, r - 1).unwrap_or(r - 1);
                                *results[i].lock().unwrap() = Some(Some(d));
                                cancel.store(true, Ordering::Relaxed);
                            }
                            Some(false) => *results[i].lock().unwrap() = Some(None),
                            None => {
                                let reason = slot.search.aborted.clone().unwrap_or_default();
                                if reason == CANCELLED {
                                    slot.search.clear_cancel();
                                } else {
                                    *abort_reason.lock().unwrap() = Some(reason);
                                    cancel.store(true, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                })
                .expect("探索スレッドを作れません")
        }).collect();
        for w in workers {
            let _ = w.join();
        }
        done.store(true, Ordering::Relaxed);
    });
    // 中止された担当の状態を戻す（次の確認で続きから使えるように）
    for sl in slots {
        sl.lock().unwrap().search.clear_cancel();
    }
    let res: Vec<Option<Option<u32>>> = results.into_iter().map(|m| m.into_inner().unwrap()).collect();
    // 詰んだ担当があれば、その中で手数の最も短いもの（同じなら先の王手）
    if let Some((i, d)) = res.iter().enumerate().filter_map(|(i, v)| v.and_then(|x| x).map(|d| (i, d))).min_by_key(|&(i, d)| (d, i)) {
        return RootQuery::Proven(i, d);
    }
    if let Some(reason) = abort_reason.into_inner().unwrap() {
        return RootQuery::Aborted(reason);
    }
    if res.iter().all(|v| *v == Some(None)) {
        RootQuery::Disproven
    } else if global.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        RootQuery::Aborted(CANCELLED.into())
    } else {
        RootQuery::Aborted("探索が完了しない".into())
    }
}

/// 品質優先の手順を、最初の確認の二重カウント対策あり・なしの2スレッドで同時に求め、先に手順を返した方を使う
/// （もう一方は中止する）。二重カウント対策は多くの問題で最初の詰みを3〜10倍速くするが、詰みを全く見つけられ
/// なくなる問題もある（2026-12-02、利用者の43手詰：対策ありは60秒で見つからず、なしは1.1秒）。
/// 記録の表のメモリの上限は2つで分ける。on_candidate（最初の詰みの知らせ）は先に見つけた方だけが呼ぶ。
pub fn quality_portfolio<'a>(
    ctx: &'a Ctx,
    rule: MudaaiRule,
    limits: LengthLimits,
    root: &Position,
    on_candidate: Option<Box<dyn FnMut(u32, &[Move], f64) + Send + 'a>>,
) -> QualityResult {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    if std::env::var("TSUME_Q_PORTFOLIO").map_or(false, |v| v == "0") {
        // 比較用：従来の1スレッド
        let mut ls = LengthSearch::new(ctx, rule, limits);
        ls.on_candidate = on_candidate;
        return ls.quality(root);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let winner = AtomicUsize::new(usize::MAX);
    let reported = AtomicBool::new(false);
    let cb = Mutex::new(on_candidate);
    let mut lim = limits.clone();
    lim.max_memory_mib = (limits.max_memory_mib / 2).max(64);
    let results: Vec<QualityResult> = std::thread::scope(|sc| {
        let hs: Vec<_> = [true, false]
            .iter()
            .enumerate()
            .map(|(i, &dc)| {
                let (cancel, winner, reported, cb, lim) = (cancel.clone(), &winner, &reported, &cb, lim.clone());
                std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn_scoped(sc, move || {
                        let _release = ThreadEnd;
                        let mut ls = LengthSearch::new(ctx, rule, lim);
                        ls.q_dc = Some(dc);
                        ls.cancel = Some(cancel.clone());
                        ls.on_candidate = Some(Box::new(move |n, line: &[Move], t| {
                            if !reported.swap(true, Ordering::Relaxed) {
                                if let Some(f) = cb.lock().unwrap().as_mut() {
                                    f(n, line, t);
                                }
                            }
                        }));
                        let q = ls.quality(root);
                        // 中止されずに手順を返せた方を勝ちとし、もう一方を止める
                        let ok = q.plies.is_some() && q.reason.as_deref() != Some(CANCELLED);
                        if ok && winner.compare_exchange(usize::MAX, i, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        q
                    })
                    .expect("探索スレッドを作れません")
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("探索スレッドが異常終了しました")).collect()
    });
    let nodes: u64 = results.iter().map(|q| q.nodes).sum();
    let w = winner.load(Ordering::SeqCst);
    let mut out = if w < results.len() {
        results.into_iter().nth(w).unwrap()
    } else {
        // どちらも手順を返せなかった（中止・上限）：理由は対策ありの方を返す
        results.into_iter().next().unwrap()
    };
    out.nodes = nodes;
    out
}

/// 探索のスレッドの終わりに、小さなメモリの使い回しの一覧（smallalloc）を返す。
struct ThreadEnd;

impl Drop for ThreadEnd {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        crate::smallalloc::release_thread_cache();
    }
}

/// 手数の検証を複数のスレッドで行う（Windows 実行版用）。
/// 2つの探索を同時に走らせ、先に最短手数を確定した方の結果を使う（もう一方は中止する）。
/// - 根の分担（root_split）：根の各王手を別々のスレッドが担当する。詰みが早く見つかるので、
///   候補の手順はこちらから知らせる。担当どうしで記録を共有しないため、詰まないことの確認は遅い。
/// - 単一スレッドの探索（LengthSearch::run）：記録を共有できるので、詰まないことの確認が速い。
/// どちらも根の判定（どれか1つの王手で詰めば詰み、全てで詰まなければ不詰）は同じで、結果は同じになる。
/// 根が玉方の手番、または threads が 1 以下なら単一スレッドだけで行う。
pub fn run_parallel<'a>(
    ctx: &'a Ctx,
    rule: MudaaiRule,
    limits: LengthLimits,
    root: &Position,
    threads: usize,
    on_candidate: Option<Box<dyn FnMut(u32, &[Move], f64) + Send + 'a>>,
) -> LengthResult {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    if threads <= 2 || root.side_to_move != Side::Attacker {
        let mut ls = LengthSearch::new(ctx, rule, limits);
        ls.on_candidate = on_candidate;
        return ls.run(root);
    }
    let stop_serial = Arc::new(AtomicBool::new(false));
    let stop_split = AtomicBool::new(false);
    let (serial, split) = std::thread::scope(|sc| {
        let serial = {
            let stop_serial = stop_serial.clone();
            let stop_split = &stop_split;
            let limits = limits.clone();
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn_scoped(sc, move || {
                    let _release = ThreadEnd;
                    let mut ls = LengthSearch::new(ctx, rule, limits);
                    ls.cancel = Some(stop_serial);
                    // 根の分担側は二重カウント対策を使うので、こちらは使わない（どちらかが効く問題で早く詰みを見つける）。
                    // 対策で詰みを見つけられない問題があった（2026-12-02、利用者の43手詰）。TSUME_SERIAL_DC=1 で従来どおり。
                    if std::env::var("TSUME_SERIAL_DC").map_or(true, |v| v != "1") {
                        ls.q_dc = Some(false);
                    }
                    let r = ls.run(root);
                    if r.plies.is_some() || r.reason.as_deref() != Some(CANCELLED) {
                        // 確定した（または上限で打ち切られた）：根の分担を止める
                        stop_split.store(true, Ordering::Relaxed);
                    }
                    r
                })
                .expect("探索スレッドを作れません")
        };
        // 分担側が先に確定しても単一スレッドの探索は止めない（確定後の独立した検査は単一スレッドの記録を
        // ヒントに使うため）。分担側は候補を知らせる役目。
        let split = root_split(ctx, rule, limits.clone(), root, threads - 1, on_candidate, &stop_split);
        (serial.join().expect("探索スレッドが異常終了しました"), split)
    });
    // 先に確定した方を使う。候補の上限は根の分担のもの（候補を知らせた方）。
    let nodes = serial.nodes + split.nodes;
    let mut r = if serial.plies.is_some() || split.plies.is_none() { serial.clone() } else { split.clone() };
    if r.plies.is_none() {
        // どちらも確定できなかった：単一スレッド側の理由を優先し、上限は分かった方を使う
        r = serial;
        if r.upper_bound.is_none() || (split.upper_bound.is_some() && split.upper_bound < r.upper_bound) {
            r.upper_bound = split.upper_bound;
            r.upper_line = split.upper_line;
        }
        if r.reason.as_deref() == Some(CANCELLED) {
            r.reason = split.reason;
        }
    } else if r.upper_bound.is_none() {
        r.upper_bound = split.upper_bound.or(r.plies);
        r.upper_line = if split.upper_line.is_empty() { r.line.clone() } else { split.upper_line };
    }
    r.nodes = nodes;
    r
}

/// 根の各王手を別々のスレッドで担当する探索（run_parallel から使う）。
fn root_split<'a>(
    ctx: &'a Ctx,
    rule: MudaaiRule,
    limits: LengthLimits,
    root: &Position,
    threads: usize,
    mut on_candidate: Option<Box<dyn FnMut(u32, &[Move], f64) + Send + 'a>>,
    global: &std::sync::atomic::AtomicBool,
) -> LengthResult {
    let start = Clock::start();
    let mut root_pos = root.clone();
    let mut moves = root_pos.tsume_moves(ctx);
    moves.sort_by_key(|m| (!m.promote, root_pos.board[m.to as usize].is_none()));
    let n = moves.len().max(1);
    // メモリは担当の数で分ける（1担当あたり最低 256MiB）
    let per = LengthLimits { max_memory_mib: (limits.max_memory_mib / n as u64).max(256), ..limits.clone() };
    let slots: Vec<std::sync::Mutex<RootSlot<'a>>> = moves
        .iter()
        .map(|&m| {
            let mut pos = root_pos.clone();
            pos.do_move(ctx, m);
            let mut search = LengthSearch::new(ctx, rule, per.clone());
            search.root_key = pos.key;
            // 根の局面へ戻る手順は詰みと認めない（単一スレッドと同じく手順上の局面として扱う）
            search.path.push(root.key);
            std::sync::Mutex::new(RootSlot { m, pos, search })
        })
        .collect();
    let max = limits.max_plies;
    let mut r = if max % 2 == 1 { max } else { max.saturating_sub(1) };
    let mut best: Option<(u32, usize)> = None;
    let mut upper: Option<(u32, Vec<Move>)> = None;
    let mut first = true;
    let mut first_time: Option<f64> = None;
    let mut reason: Option<String> = None;
    let debug = std::env::var_os("TSUME_DEBUG").is_some();
    while r >= 1 && !moves.is_empty() {
        if debug {
            eprintln!("[調査] {r}手以内を確認中（並列 {threads}）：{:.1} 秒", start.elapsed_seconds());
        }
        // 最初の確認の後は、候補を出す役目に限る：最初の確認の3倍（最低2秒）を超える確認は
        // 単一スレッドの探索に任せて止める（CPU の取り合いで確定が遅くなるのを避ける）。
        let budget = first_time.map(|t: f64| (t * 3.0).max(2.0));
        let tq = start.elapsed_seconds();
        let q = root_query(&slots, r, threads, first, global, budget);
        if first_time.is_none() {
            first_time = Some(start.elapsed_seconds() - tq);
        }
        match q {
            RootQuery::Proven(i, dc) => {
                first = false;
                let mut g = slots[i].lock().unwrap();
                let slot = &mut *g;
                // 記録をたどり直すと手数がさらに短く分かることがある
                let (dl, sub) = slot.search.candidate_line(&slot.pos, dc);
                let d = dl.min(dc) + 1;
                let mut line = vec![slot.m];
                line.extend(sub);
                let t = start.elapsed_seconds();
                if let Some(f) = on_candidate.as_mut() {
                    f(d, &line, t);
                }
                upper = Some((d, line));
                best = Some((d, i));
                if d < 3 {
                    break;
                }
                r = d - 2;
            }
            RootQuery::Disproven => break,
            RootQuery::Aborted(why) => {
                reason = Some(why);
                break;
            }
        }
    }
    let nodes_of = |slots: &[std::sync::Mutex<RootSlot<'a>>]| slots.iter().map(|s| s.lock().unwrap().search.nodes).sum::<u64>();
    let (plies, line, ends_with_mudaai) = match (best, &reason) {
        (Some((d, _)), None) => {
            // 確定した最短手数 d：d-1 手以内に詰む王手のうち、成・駒取りを先に並べた順で最初の手を選び、
            // その担当の記録から手順を取り出す。
            let mut chosen: Option<(usize, Vec<Move>, bool)> = None;
            for (i, sl) in slots.iter().enumerate() {
                let mut g = sl.lock().unwrap();
                let slot = &mut *g;
                if slot.search.proven_within(&mut slot.pos, Kind::And, d - 1) == Some(true) {
                    let pos = slot.pos.clone();
                    let (sub, mudaai) = slot.search.extract_line(&pos, d - 1);
                    let mut line = vec![slot.m];
                    line.extend(sub);
                    chosen = Some((i, line, mudaai));
                    break;
                }
            }
            match chosen {
                Some((_, line, mudaai)) => (Some(d), line, mudaai),
                None => (None, Vec::new(), false),
            }
        }
        _ => (None, Vec::new(), false),
    };
    let ok = plies.is_some();
    LengthResult {
        plies,
        line,
        ends_with_mudaai,
        upper_bound: upper.as_ref().map(|(d, _)| *d),
        upper_line: upper.map(|(_, l)| l).unwrap_or_default(),
        reason: if ok {
            None
        } else {
            Some(reason.unwrap_or_else(|| if moves.is_empty() { "王手がない".into() } else { format!("{max}手以内の詰みを確認できない") }))
        },
        check: None,
        nodes: nodes_of(&slots),
        elapsed_seconds: start.elapsed_seconds(),
    }
}
