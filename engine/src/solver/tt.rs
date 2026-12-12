//! df-pn 用の局面表（省メモリ版）。
//!
//! - 盤面（と手番）の鍵で引き、同じ盤面について攻め方の持ち駒ごとに複数の記録を持つ。
//! - 持ち駒は種類ごとのビット欄に詰めた128ビット値で表す。各欄の上に見張りビットを置き、
//!   「a の全種類が b 以下」を1回の引き算で判定する。
//! - 開番地法の固定長配列（1件40バイト）。上限に近づいたら整理（不要な記録の削除）する。
//! - 循環に依存した暫定の不詰の依存先は件数が少ないため、別の表で持つ。

use std::collections::HashMap;

/// 持ち駒をビット欄に詰める方式。
#[derive(Clone, Debug)]
pub struct HandCodec {
    /// 種類ごとの (ビット位置, 欄の幅)。幅0は持ち駒にならない種類。
    fields: Vec<(u32, u32)>,
    /// 見張りビットの集合。
    guards: u128,
}

impl HandCodec {
    /// 各種類の総枚数から作る。128ビットに収まらなければ None。
    pub fn new(inventory: &[u8]) -> Option<HandCodec> {
        let mut fields = Vec::with_capacity(inventory.len());
        let mut pos = 0u32;
        let mut guards = 0u128;
        for &n in inventory {
            if n == 0 {
                fields.push((pos, 0));
                continue;
            }
            let w = 8 - (n as u8).leading_zeros(); // n を表せる幅
            if pos + w + 1 > 128 {
                return None;
            }
            fields.push((pos, w));
            guards |= 1u128 << (pos + w);
            pos += w + 1;
        }
        Some(HandCodec { fields, guards })
    }

    pub fn pack(&self, hand: &[u8]) -> u128 {
        let mut v = 0u128;
        for (k, &(p, w)) in self.fields.iter().enumerate() {
            if w > 0 {
                v |= (hand[k] as u128) << p;
            }
        }
        v
    }

    pub fn unpack(&self, v: u128) -> Vec<u8> {
        self.fields
            .iter()
            .map(|&(p, w)| if w == 0 { 0 } else { ((v >> p) & ((1u128 << w) - 1)) as u8 })
            .collect()
    }

    /// 種類 k の枚数。
    #[inline]
    pub fn get(&self, v: u128, k: usize) -> u8 {
        let (p, w) = self.fields[k];
        if w == 0 { 0 } else { ((v >> p) & ((1u128 << w) - 1)) as u8 }
    }

    /// 種類 k の枚数を x にする（x は総枚数以下であること）。
    #[inline]
    pub fn set(&self, v: u128, k: usize, x: u8) -> u128 {
        let (p, w) = self.fields[k];
        if w == 0 {
            return v;
        }
        (v & !(((1u128 << w) - 1) << p)) | (x as u128) << p
    }

    /// 種類ごとの最大。
    pub fn max(&self, a: u128, b: u128) -> u128 {
        let mut v = a;
        for k in 0..self.fields.len() {
            let y = self.get(b, k);
            if y > self.get(v, k) {
                v = self.set(v, k, y);
            }
        }
        v
    }

    /// 種類ごとの最小。
    pub fn min(&self, a: u128, b: u128) -> u128 {
        let mut v = a;
        for k in 0..self.fields.len() {
            let y = self.get(b, k);
            if y < self.get(v, k) {
                v = self.set(v, k, y);
            }
        }
        v
    }

    /// a の全種類が b 以下か。
    #[inline]
    pub fn le(&self, a: u128, b: u128) -> bool {
        ((b | self.guards).wrapping_sub(a)) & self.guards == self.guards
    }
}

pub const PN_INF: u32 = u32::MAX;
const TENTATIVE_BIT: u32 = 1 << 31;

/// 局面表の1件（40バイト）。
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Slot {
    /// 盤面の鍵（0 は空き）。
    pub bkey: u64,
    pub hand_lo: u64,
    pub hand_hi: u64,
    pub pn: u32,
    pub dn: u32,
    /// この局面以下の探索局面数（飽和加算）。
    pub work: u32,
    /// 最上位ビット：暫定の不詰（依存先は別表）。
    /// 下位31ビット：詰みを証明した王手（攻め方の手番の局面、符号化した指し手＋1。0 は記録なし）。
    pub tentative: u32,
}

impl Slot {
    #[inline]
    pub fn hand(&self) -> u128 {
        ((self.hand_hi as u128) << 64) | self.hand_lo as u128
    }
    #[inline]
    pub fn settled(&self) -> bool {
        self.pn == 0 || (self.dn == 0 && !self.is_tentative())
    }
    #[inline]
    pub fn is_tentative(&self) -> bool {
        self.tentative & TENTATIVE_BIT != 0
    }
    /// 記録した王手（符号化した値）。記録がなければ None。
    #[inline]
    pub fn best_move(&self) -> Option<u32> {
        let v = self.tentative & !TENTATIVE_BIT;
        if v == 0 { None } else { Some(v - 1) }
    }
}

pub struct Table {
    slots: Vec<Slot>,
    mask: usize,
    count: usize,
    /// 上限（件数）。None なら必要に応じて拡張する。
    max_slots: Option<usize>,
    /// 暫定の不詰の依存先 (盤面の鍵, 持ち駒) → 依存先
    targets: HashMap<(u64, u128), Box<[u64]>>,
}

pub const SLOT_BYTES: usize = std::mem::size_of::<Slot>();

impl Table {
    /// memory_bytes が Some なら、その範囲に収まる固定の大きさにする。
    pub fn new(memory_bytes: Option<u64>) -> Table {
        let (cap, max_slots) = match memory_bytes {
            Some(b) => {
                let n = (b as usize / SLOT_BYTES).max(1024);
                let cap = 1usize << (usize::BITS - 1 - n.leading_zeros()); // n 以下の2のべき
                (cap, Some(cap))
            }
            None => (1 << 20, None),
        };
        Table {
            slots: vec![Slot::default(); cap],
            mask: cap - 1,
            count: 0,
            max_slots,
            targets: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// 使用中の割合が整理の目安（75%）を超えたか。
    pub fn needs_gc(&self) -> bool {
        self.max_slots.is_some() && self.count * 4 > self.slots.len() * 3
    }

    #[inline]
    fn home(&self, bkey: u64) -> usize {
        (bkey.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20) as usize & self.mask
    }

    /// 同じ盤面の記録をすべて訪れる。
    #[inline]
    pub fn for_each<F: FnMut(&Slot) -> bool>(&self, bkey: u64, mut f: F) {
        let mut i = self.home(bkey);
        loop {
            let s = &self.slots[i];
            if s.bkey == 0 {
                return;
            }
            if s.bkey == bkey && !f(s) {
                return;
            }
            i = (i + 1) & self.mask;
        }
    }

    pub fn targets_of(&self, bkey: u64, hand: u128) -> Option<&[u64]> {
        self.targets.get(&(bkey, hand)).map(|b| &**b)
    }

    /// 記録する。同じ盤面・同じ持ち駒の記録があれば更新する。
    /// 表が満杯で記録できない場合は false。
    /// best は詰みを証明した王手の符号＋1（0 は記録なし）。
    pub fn store(&mut self, bkey: u64, hand: u128, pn: u32, dn: u32, work: u32, targets: Option<&[u64]>, best: u32) -> bool {
        let flags = ((targets.is_some() as u32) << 31) | (best & !TENTATIVE_BIT);
        if self.max_slots.is_none() && self.count * 10 > self.slots.len() * 7 {
            self.grow();
        }
        let mut i = self.home(bkey);
        let mut probes = 0;
        let len = self.slots.len();
        loop {
            let s = &mut self.slots[i];
            if s.bkey == 0 {
                if self.count + 1 >= len {
                    return false;
                }
                *s = Slot {
                    bkey,
                    hand_lo: hand as u64,
                    hand_hi: (hand >> 64) as u64,
                    pn,
                    dn,
                    work,
                    tentative: flags,
                };
                self.count += 1;
                break;
            }
            if s.bkey == bkey && s.hand() == hand {
                s.pn = pn;
                s.dn = dn;
                s.work = s.work.saturating_add(work);
                s.tentative = flags;
                break;
            }
            i = (i + 1) & self.mask;
            probes += 1;
            if probes > self.slots.len() {
                return false;
            }
        }
        match targets {
            Some(t) => {
                self.targets.insert((bkey, hand), t.into());
            }
            None => {
                if !self.targets.is_empty() {
                    self.targets.remove(&(bkey, hand));
                }
            }
        }
        true
    }

    fn grow(&mut self) {
        let old = std::mem::take(&mut self.slots);
        self.slots = vec![Slot::default(); old.len() * 2];
        self.mask = self.slots.len() - 1;
        self.count = 0;
        for s in old {
            if s.bkey != 0 {
                self.reinsert(s);
            }
        }
    }

    fn reinsert(&mut self, s: Slot) {
        let mut i = self.home(s.bkey);
        while self.slots[i].bkey != 0 {
            i = (i + 1) & self.mask;
        }
        self.slots[i] = s;
        self.count += 1;
    }

    /// 整理：確定した記録（詰み・確定した不詰）は残し、探索量の少ない未確定の記録から消して
    /// 使用率を target_ratio 以下にする。消し切れなければ false。
    pub fn gc(&mut self, target_ratio: f64) -> bool {
        let goal = (self.slots.len() as f64 * target_ratio) as usize;
        let mut threshold = 1u32;
        let mut kept: Vec<Slot> = self.slots.iter().copied().filter(|s| s.bkey != 0).collect();
        while kept.len() > goal {
            let before = kept.len();
            kept.retain(|s| s.settled() || s.work >= threshold);
            if threshold >= u32::MAX / 2 {
                break;
            }
            threshold = threshold.saturating_mul(2);
            if kept.len() == before && kept.iter().all(|s| s.settled()) {
                break;
            }
        }
        // 未確定の暫定記録の依存先も消えた記録に合わせて削除する
        self.slots.iter_mut().for_each(|s| *s = Slot::default());
        self.count = 0;
        let mut alive = std::collections::HashSet::new();
        for s in kept {
            if s.is_tentative() {
                alive.insert((s.bkey, s.hand()));
            }
            self.reinsert(s);
        }
        self.targets.retain(|k, _| alive.contains(k));
        self.count <= goal
    }
}
