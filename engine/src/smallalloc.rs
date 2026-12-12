//! 小さなメモリの確保を、スレッドごとの空きの一覧で使い回すメモリ管理（Windows 実行版用）。
//!
//! 探索では、手の一覧・子の値の配列など数百バイト程度の確保と解放を1局面ごとに何度も行う。
//! Windows の標準のヒープ（HeapAlloc）では、これが全体の約1割を占めていた（2026-11-22 計測）。
//! ここでは 2KiB 以下・整列16バイト以下の確保を16バイト単位の大きさの種類に分け、
//! 解放された領域をスレッドごとの一覧に残して次の確保に使う。大きな確保（記録の表など）は標準のまま。
//!
//! - 種類ごとの領域は、必ずその種類の大きさ（16の倍数）で標準の確保から得るので、
//!   別のスレッドで解放された領域をそのスレッドの一覧に入れてもよい。
//! - 一覧に残す量は種類ごとに 32KiB までとし、超えた分は標準の解放に戻す（使い回しで抱え込み続けない）。
//! - スレッドが終わると、その一覧に残った領域は戻らない（探索のスレッド数は少ないので問題にしない）。
//!
//! 実行ファイル側で `#[global_allocator] static A: SmallAlloc = SmallAlloc;` として使う。
//! WebAssembly 版では使わない。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;

/// 使い回す最大の大きさ（バイト）。
const MAX_SMALL: usize = 2048;
/// 大きさの刻み（バイト）。整列の上限も兼ねる。
const GRAIN: usize = 16;
const CLASSES: usize = MAX_SMALL / GRAIN;
/// 種類ごとに一覧に残す最大のバイト数（1スレッドで最大 128種類×32KiB＝4MiB）。
const KEEP_BYTES: usize = 32 * 1024;

thread_local! {
    /// 種類ごとの空きの一覧の先頭（空き領域の先頭8バイトに次の空き領域を書く）。
    static HEADS: [Cell<*mut u8>; CLASSES] = const { [const { Cell::new(null_mut()) }; CLASSES] };
    /// 種類ごとの一覧の長さ。
    static COUNTS: [Cell<u32>; CLASSES] = const { [const { Cell::new(0) }; CLASSES] };
}

pub struct SmallAlloc;

/// 使い回しの対象なら種類の番号を返す。
#[inline]
fn class_of(layout: &Layout) -> Option<usize> {
    let size = layout.size();
    if size == 0 || size > MAX_SMALL || layout.align() > GRAIN {
        None
    } else {
        Some((size - 1) / GRAIN)
    }
}

/// 種類の番号に対応する標準の確保の形。
#[inline]
fn class_layout(c: usize) -> Layout {
    // 大きさは16の倍数、整列は16。どちらも有効な値なので失敗しない。
    unsafe { Layout::from_size_align_unchecked((c + 1) * GRAIN, GRAIN) }
}

unsafe impl GlobalAlloc for SmallAlloc {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match class_of(&layout) {
            None => System.alloc(layout),
            Some(c) => {
                // スレッドの終了処理中などで一覧を使えないときは標準の確保にする
                let p = HEADS
                    .try_with(|h| {
                        let p = h[c].get();
                        if !p.is_null() {
                            h[c].set(*(p as *mut *mut u8));
                            let _ = COUNTS.try_with(|n| n[c].set(n[c].get() - 1));
                        }
                        p
                    })
                    .unwrap_or(null_mut());
                if p.is_null() {
                    System.alloc(class_layout(c))
                } else {
                    p
                }
            }
        }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        match class_of(&layout) {
            None => System.dealloc(ptr, layout),
            Some(c) => {
                let kept = COUNTS
                    .try_with(|n| {
                        if n[c].get() as usize >= KEEP_BYTES / ((c + 1) * GRAIN) {
                            return false;
                        }
                        HEADS
                            .try_with(|h| {
                                *(ptr as *mut *mut u8) = h[c].get();
                                h[c].set(ptr);
                            })
                            .is_ok()
                            && {
                                n[c].set(n[c].get() + 1);
                                true
                            }
                    })
                    .unwrap_or(false);
                if !kept {
                    System.dealloc(ptr, class_layout(c));
                }
            }
        }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = Layout::from_size_align_unchecked(new_size, layout.align());
        let (old_c, new_c) = (class_of(&layout), class_of(&new_layout));
        match (old_c, new_c) {
            // どちらも大きい：標準の realloc に任せる
            (None, None) => System.realloc(ptr, layout, new_size),
            // 同じ種類に収まる：そのまま使える
            (Some(a), Some(b)) if a == b => ptr,
            _ => {
                let q = self.alloc(new_layout);
                if !q.is_null() {
                    std::ptr::copy_nonoverlapping(ptr, q, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
                q
            }
        }
    }
}

/// このスレッドの空きの一覧に残った領域を、すべて標準の解放に戻す。
/// スレッドの終わりに呼ぶ（呼ばないと、終わったスレッドの一覧の領域は戻らない）。
/// SmallAlloc を使っていない実行ファイルでは一覧は常に空なので、何もしない。
pub fn release_thread_cache() {
    let _ = HEADS.try_with(|h| {
        let _ = COUNTS.try_with(|n| {
            for c in 0..CLASSES {
                let mut p = h[c].get();
                while !p.is_null() {
                    // 安全性：一覧の領域は class_layout(c) で確保され、先頭に次の領域を書いてある
                    unsafe {
                        let next = *(p as *mut *mut u8);
                        System.dealloc(p, class_layout(c));
                        p = next;
                    }
                }
                h[c].set(null_mut());
                n[c].set(0);
            }
        });
    });
}

/// 作ると、捨てられるとき（スレッドの処理の終わり）に release_thread_cache を呼ぶ。
pub struct ReleaseOnDrop;

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        release_thread_cache();
    }
}
