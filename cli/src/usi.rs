//! 詰将棋AI の USI エンジン版（ShogiGUI などの GUI に詰将棋エンジンとして登録して使う）。
//!
//! 対応するコマンド：usi / isready / setoption / usinewgame / position / go mate / stop / quit。
//! 「go mate」以外の go（対局）は対応しないので bestmove resign を返す。
//!
//! 手番の側を攻め方として詰将棋を解く。手順の返し方（ReturnMode）：
//! - Quality（既定、2026-12-02 に利用者の指示で Verified から変更）：最初の詰みの後、探索量の枠（最初の詰みまでの局面数×3）の中で手順を磨いて返す
//!   （玉方は確かめた範囲で最も長く逃れる応手。最短・最長は保証なし、独立した検査は未実施）。
//! - Verified：最短手数（攻め方最短・玉方最長）を確定し、独立した検査を通った手順だけを返す。
//!   検査を通らなければ checkmate timeout を返し、理由と候補を info string で知らせる。
//! - FirstFound：見つけた最初の詰み手順をすぐ返す（最短・最長は未確認。他のエンジンとの速さの比較用）。
//! 無駄合いの扱い（Mudaai）は USI では伝えられないので、エンジンの設定で決める（既定は除外の基準 v2）。

use std::io::{BufRead, Write};

// 小さなメモリの確保を使い回す（engine/src/smallalloc.rs）
#[global_allocator]
static ALLOC: tsume_engine::smallalloc::SmallAlloc = tsume_engine::smallalloc::SmallAlloc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tsume_engine::position::Move;
use tsume_engine::problem::load_problem;
use tsume_engine::sfen::{move_to_usi, problem_from_position, DefenderHand};
use tsume_engine::solver::length::{run_parallel, LengthLimits, MudaaiRule, STOPPED};
use tsume_engine::solver::lencheck::CheckOutcome;
use tsume_engine::solver::{solve, Limits, Status};

/// 送る文字の符号化を UTF-8 にするか（オプション Encoding=UTF-8）。既定は Shift_JIS（ShogiGUI が Shift_JIS で読むため）。
static UTF8_OUT: AtomicBool = AtomicBool::new(false);

/// 1行を送る（GUI が読めるよう毎回 flush する）。
/// 日本語を UTF-8 のまま送ると、Shift_JIS で読む GUI では文字化けし、行末の改行まで文字の一部として
/// 読まれて次の行とつながる（ShogiGUI で確認、2026-11-28）。そのため既定では Shift_JIS に変換して送る。
fn send(line: &str) {
    let out = std::io::stdout();
    let mut o = out.lock();
    if UTF8_OUT.load(Ordering::Relaxed) || line.is_ascii() {
        let _ = writeln!(o, "{line}");
    } else {
        let _ = o.write_all(&to_sjis(line));
        let _ = o.write_all(b"\n");
    }
    let _ = o.flush();
}

/// 探索の終わりに、経過時間・探索局面数・1秒あたりの局面数（nps）を送る（GUI の「ノード数」「NPS」に出る）。
/// 局面数は全スレッドの合計。
fn send_stats(ms: u128, nodes: u64) {
    let nps = if ms > 0 { (nodes as u128 * 1000 / ms) as u64 } else { 0 };
    send(&format!("info time {ms} nodes {nodes} nps {nps}"));
}

/// 返す手順を、経過時間・探索局面数・nps 付きの読み筋として送る（GUI の思考の表で、最後の行にも時間が出るように）。
fn send_result_pv(ms: u128, nodes: u64, plies: usize, pv: &str) {
    let nps = if ms > 0 { (nodes as u128 * 1000 / ms) as u64 } else { 0 };
    send(&format!("info depth {plies} time {ms} nodes {nodes} nps {nps} pv {pv}"));
}

/// 探索の結果（checkmate）を送ったか。見張りのスレッドは、送った後には途中経過を送らない。
/// 鍵を取ってから「送ったか」を見て送るので、checkmate の後に info が届くことはない。
static RESULT_SENT: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// 探索の結果（checkmate 行）を送る。以後、見張りのスレッドは途中経過を送らない。
fn send_checkmate(line: &str) {
    let mut sent = RESULT_SENT.lock().unwrap();
    *sent = true;
    send(line);
}

/// 探索中の途中経過を1秒ごとに送る見張りのスレッド。捨てられると止まる。
struct ProgressMonitor {
    done: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ProgressMonitor {
    fn start(progress: Arc<std::sync::atomic::AtomicU64>, start: std::time::Instant) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let d = done.clone();
        let handle = std::thread::spawn(move || {
            let mut next = 1000u128;
            while !d.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let ms = start.elapsed().as_millis();
                if ms >= next {
                    let sent = RESULT_SENT.lock().unwrap();
                    if *sent || d.load(Ordering::Relaxed) {
                        break;
                    }
                    send_stats(ms, progress.load(Ordering::Relaxed));
                    next = ms + 1000;
                }
            }
        });
        ProgressMonitor { done, handle: Some(handle) }
    }
}

impl Drop for ProgressMonitor {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// 文字列を Shift_JIS（コードページ 932）に変換する。Windows の標準の変換機能を使う。
/// 表せない文字は「?」になる。
#[cfg(windows)]
fn to_sjis(s: &str) -> Vec<u8> {
    #[link(name = "kernel32")]
    extern "system" {
        fn WideCharToMultiByte(
            code_page: u32,
            flags: u32,
            wide: *const u16,
            wide_len: i32,
            out: *mut u8,
            out_len: i32,
            default_char: *const u8,
            used_default: *mut i32,
        ) -> i32;
    }
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return Vec::new();
    }
    // 安全性：入力は長さ付きの UTF-16、出力は求めた長さの領域。
    unsafe {
        let n = WideCharToMultiByte(932, 0, w.as_ptr(), w.len() as i32, std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null_mut());
        if n <= 0 {
            return s.as_bytes().to_vec();
        }
        let mut v = vec![0u8; n as usize];
        let m = WideCharToMultiByte(932, 0, w.as_ptr(), w.len() as i32, v.as_mut_ptr(), n, std::ptr::null(), std::ptr::null_mut());
        v.truncate(m.max(0) as usize);
        v
    }
}

#[cfg(not(windows))]
fn to_sjis(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

#[derive(Clone)]
struct Options {
    hash_mib: u64,
    threads: usize,
    mudaai: MudaaiRule,
    first_found: bool,
    /// ReturnMode=Quality（品質を優先した速い手順）
    quality: bool,
    defender_hand: DefenderHand,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            // 記録に使うメモリの上限（MiB）。2026-12-03 に 512 から 8192 へ（利用者の指示。73手の煙詰は512では足りなかった）。
            // 上限であって最初から確保するわけではない。
            hash_mib: 8192,
            threads: 0,
            mudaai: MudaaiRule::Exclude,
            first_found: false,
            quality: true,
            defender_hand: DefenderHand::FromSfen,
        }
    }
}

fn print_options() {
    send("option name USI_Hash type spin default 8192 min 64 max 65536");
    send("option name Threads type spin default 0 min 0 max 256");
    send("option name Mudaai type combo default Exclude var Exclude var ExcludeV3 var Include");
    send("option name ReturnMode type combo default Quality var Verified var FirstFound var Quality");
    send("option name DefenderHand type combo default Sfen var Sfen var Remaining");
    send("option name Encoding type combo default SJIS var SJIS var UTF-8");
}

/// 「setoption name X value Y」を反映する。
fn set_option(opts: &mut Options, args: &[&str]) {
    let name_at = args.iter().position(|&a| a == "name");
    let value_at = args.iter().position(|&a| a == "value");
    let (Some(n), Some(v)) = (name_at, value_at) else { return };
    let name = args[n + 1..v].join(" ");
    let value = args[v + 1..].join(" ");
    match name.as_str() {
        "USI_Hash" => {
            if let Ok(x) = value.parse() {
                opts.hash_mib = x;
            }
        }
        "Threads" => {
            if let Ok(x) = value.parse() {
                opts.threads = x;
            }
        }
        "Mudaai" => {
            opts.mudaai = match value.as_str() {
                "Include" => MudaaiRule::Include,
                "ExcludeV3" => MudaaiRule::ExcludeAny,
                _ => MudaaiRule::Exclude,
            }
        }
        "ReturnMode" => {
            opts.first_found = value == "FirstFound";
            opts.quality = value == "Quality";
        }
        "Encoding" => UTF8_OUT.store(value.eq_ignore_ascii_case("UTF-8") || value.eq_ignore_ascii_case("UTF8"), Ordering::Relaxed),
        "DefenderHand" => {
            opts.defender_hand = if value == "Remaining" { DefenderHand::Remaining } else { DefenderHand::FromSfen }
        }
        _ => send(&format!("info string 未対応のオプション：{name}")),
    }
}

/// 手順を「checkmate」の後ろに付ける文字列にする。
fn usi_line(ctx: &tsume_engine::position::Ctx, line: &[Move], flipped: bool) -> String {
    line.iter().map(|&m| move_to_usi(ctx, m, flipped)).collect::<Vec<_>>().join(" ")
}

/// 「go mate」の探索。結果は checkmate 行として必ず1回だけ送る。
fn go_mate(position: &[String], opts: &Options, seconds: Option<f64>, stop: Arc<AtomicBool>) {
    let args: Vec<&str> = position.iter().map(|s| s.as_str()).collect();
    let rule_name = if opts.mudaai == MudaaiRule::Include { "include" } else { "exclude" };
    let sp = match problem_from_position(&args, opts.defender_hand, rule_name) {
        Ok(p) => p,
        Err(e) => {
            send(&format!("info string 局面を読めません：{e}"));
            send_checkmate("checkmate notimplemented");
            return;
        }
    };
    let lp = match load_problem(&sp.problem) {
        Ok(lp) => lp,
        Err(e) => {
            send(&format!("info string 詰将棋の局面として扱えません：{e}"));
            send_checkmate("checkmate notimplemented");
            return;
        }
    };
    let ctx = &lp.ctx;
    let flipped = sp.flipped;
    let rule = opts.mudaai;
    let start = std::time::Instant::now();
    // 途中経過：探索中も1秒ごとに経過時間・局面数・nps を送る（GUI で動いていることが分かるように。2026-12-03）
    *RESULT_SENT.lock().unwrap() = false;
    let progress = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let _monitor = ProgressMonitor::start(progress.clone(), start);
    let threads = if opts.threads == 0 { std::thread::available_parallelism().map_or(1, |n| n.get()) } else { opts.threads };

    // ReturnMode=Quality：品質を優先した速い手順（単一スレッド。最短・最長は時間内の確認のみ）
    if opts.quality && lp.position.side_to_move == tsume_engine::piece::Side::Attacker {
        let lim = LengthLimits { max_seconds: seconds, max_memory_mib: opts.hash_mib, stop: Some(stop.clone()), progress: Some(progress.clone()), ..LengthLimits::default() };
        // 二重カウント対策あり・なしの2スレッドで同時に求め、先に手順を返した方を使う（length::quality_portfolio）
        let on_first: Box<dyn FnMut(u32, &[Move], f64) + Send + '_> = Box::new(move |n, line, t| {
            send(&format!("info string 最初の詰み：{n}手（{t:.2} 秒）。手順を磨いています"));
            send(&format!("info depth {n} time {} pv {}", (t * 1000.0) as u64, usi_line(ctx, line, flipped)));
        });
        let q = tsume_engine::solver::length::quality_portfolio(ctx, rule, lim, &lp.position, Some(on_first));
        let ms = start.elapsed().as_millis();
        send_stats(ms, q.nodes);
        if q.plies.is_some() && !q.line.is_empty() {
            send(&format!(
                "info string {}手の手順を返します（品質優先：玉方は確かめた範囲で最も長く逃れる応手、最短・最長は保証なし、独立した検査は未実施{}）",
                q.line.len(),
                if q.cut_short { "、探索量の枠を過ぎた部分あり" } else { "" }
            ));
            let pv = usi_line(ctx, &q.line, flipped);
            send_result_pv(ms, q.nodes, q.line.len(), &pv);
            send_checkmate(&format!("checkmate {pv}"));
            return;
        }
        let reason = q.reason.unwrap_or_default();
        if reason == STOPPED || reason.contains("上限") {
            send(&format!("info string 未完了：{reason}"));
            send_checkmate("checkmate timeout");
            return;
        }
        // 詰みが見つからない：通常の手順（Verified と同じ流れ）で詰み・不詰を確かめる
        send(&format!("info string {reason}。通常の確認に切り替えます"));
    }

    // 1. 手数の検証（攻め方最短・玉方最長）。候補が出るたびに知らせる。
    let first: Arc<Mutex<Option<Vec<Move>>>> = Arc::new(Mutex::new(None));
    let on_candidate: Box<dyn FnMut(u32, &[Move], f64) + Send + '_> = {
        let (first, stop) = (first.clone(), stop.clone());
        let first_found = opts.first_found;
        Box::new(move |n, line, t| {
            send(&format!("info string 候補：{n}手以内に詰み（最短は確認中、{t:.1} 秒）"));
            // 深さ（手数）と経過時間を付けて送る（GUI の思考の表に出る）
            send(&format!("info depth {n} time {} pv {}", (t * 1000.0) as u64, usi_line(ctx, line, flipped)));
            let mut f = first.lock().unwrap();
            if f.is_none() {
                *f = Some(line.to_vec());
                if first_found {
                    // 最初の候補で探索を止めて返す
                    stop.store(true, Ordering::Relaxed);
                }
            }
        })
    };
    let lim = LengthLimits { max_seconds: seconds, max_memory_mib: opts.hash_mib, stop: Some(stop.clone()), progress: Some(progress.clone()), ..LengthLimits::default() };
    let r = run_parallel(ctx, rule, lim, &lp.position, threads, Some(on_candidate));
    let ms = start.elapsed().as_millis();
    send_stats(ms, r.nodes);

    if let Some(n) = r.plies {
        let verified = matches!(r.check, Some(CheckOutcome::Verified(_)));
        let check = r.check.as_ref().map_or("独立した検査は未実施".to_string(), |c| c.describe());
        send(&format!(
            "info string {n}手詰（最短手数を確定、{}）{}、{}",
            rule.describe(),
            if r.ends_with_mudaai { "、最後は以下無駄合い" } else { "" },
            check
        ));
        if verified || opts.first_found {
            let pv = usi_line(ctx, &r.line, flipped);
            send_result_pv(ms, r.nodes, r.line.len(), &pv);
            send_checkmate(&format!("checkmate {pv}"));
        } else {
            send("info string 独立した検査を通っていないため手順を返しません（ReturnMode=FirstFound なら返します）");
            send_checkmate("checkmate timeout");
        }
        return;
    }
    if opts.first_found {
        if let Some(line) = first.lock().unwrap().take() {
            send(&format!("info string 最初に見つけた手順を返します（{}手、最短・最長は未確認、独立した検査は未実施）", line.len()));
            let pv = usi_line(ctx, &line, flipped);
            send_result_pv(ms, r.nodes, line.len(), &pv);
            send_checkmate(&format!("checkmate {pv}"));
            return;
        }
    }
    let reason = r.reason.clone().unwrap_or_default();
    let aborted = reason == STOPPED || reason.contains("上限");
    if aborted {
        send(&format!("info string 未完了：{reason}"));
        if let Some(u) = r.upper_bound {
            send(&format!("info string 確認できた上限：{u}手以内に詰む（手順は候補、最短は未確認）"));
        }
        send_checkmate("checkmate timeout");
        return;
    }

    // 2. 手数の上限（99手）以内に詰まない：詰み探索（df-pn、無駄合い込み）で詰み・不詰を確かめる
    send(&format!("info string {reason}。詰み探索で詰み・不詰を確かめます"));
    let remain = seconds.map(|s| (s - start.elapsed().as_secs_f64()).max(0.1));
    let limits = Limits { max_seconds: remain, max_memory_mib: Some(opts.hash_mib), stop: Some(stop.clone()), ..Limits::default() };
    let s = solve(ctx, &lp.position, &limits);
    let ms2 = start.elapsed().as_millis();
    send_stats(ms2, r.nodes + s.nodes);
    match &s.status {
        Status::NoMate => {
            send(&format!("info string 不詰（不詰の証拠を検査済み：{} 局面）", s.proof_nodes));
            send_checkmate("checkmate nomate");
        }
        Status::Mate => {
            send(&format!(
                "info string 詰み（証明木を検査済み：{} 局面）。手順は{}手・無駄合い込みで、最短・最長は未確認",
                s.proof_nodes,
                s.main_line.len()
            ));
            let pv = usi_line(ctx, &s.main_line, flipped);
            send_result_pv(ms2, r.nodes + s.nodes, s.main_line.len(), &pv);
            send_checkmate(&format!("checkmate {pv}"));
        }
        Status::Unknown(why) => {
            send(&format!("info string 未完了：{}", why.describe()));
            send_checkmate("checkmate timeout");
        }
    }
}

/// 起動時の優先度を調べ、「通常」より低ければ「通常」に戻し、省電力の制限（効率モード）を外すよう Windows に頼む。
/// GUI がエンジンを低い優先度で起動すると、Windows 11 では省電力の扱いになり、低速のコアに回されたりクロックを
/// 下げられたりして、探索が数倍遅くなる（2026-12-03、ShogiGUI で NPS が直接起動の約3分の1だった）。
/// 返り値は知らせる文（GUI の「info string」で表示する）。
#[cfg(windows)]
fn raise_priority() -> String {
    type Handle = *mut core::ffi::c_void;
    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetPriorityClass(h: Handle) -> u32;
        fn SetPriorityClass(h: Handle, class: u32) -> i32;
        fn SetProcessInformation(h: Handle, class: i32, info: *const core::ffi::c_void, size: u32) -> i32;
    }
    const IDLE: u32 = 0x40;
    const BELOW_NORMAL: u32 = 0x4000;
    const NORMAL: u32 = 0x20;
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const EXECUTION_SPEED: u32 = 0x1;
    // 安全性：自分のプロセスの擬似ハンドルに対する、文書化された呼び出しだけ。
    unsafe {
        let h = GetCurrentProcess();
        let before = GetPriorityClass(h);
        let name = |c: u32| match c {
            IDLE => "低",
            BELOW_NORMAL => "通常以下",
            NORMAL => "通常",
            0x8000 => "通常以上",
            0x80 => "高",
            0x100 => "リアルタイム",
            _ => "不明",
        };
        let mut msg = format!("起動時の優先度：{}", name(before));
        if before == IDLE || before == BELOW_NORMAL {
            if SetPriorityClass(h, NORMAL) != 0 {
                msg += " → 通常に変更";
            }
        }
        // 省電力の制限を外す（ControlMask に入れて StateMask を 0 にすると「制限しない」）
        let st = PowerThrottling { version: 1, control_mask: EXECUTION_SPEED, state_mask: 0 };
        let ok = SetProcessInformation(h, PROCESS_POWER_THROTTLING, &st as *const _ as *const core::ffi::c_void, std::mem::size_of::<PowerThrottling>() as u32);
        msg += if ok != 0 { "、省電力の制限なし" } else { "、省電力の制限の変更に失敗" };
        msg
    }
}

#[cfg(not(windows))]
fn raise_priority() -> String {
    String::new()
}

fn main() {
    let priority_note = raise_priority();
    let mut opts = Options::default();
    let mut position: Vec<String> = Vec::new();
    let mut stop = Arc::new(AtomicBool::new(false));
    let mut worker: Option<std::thread::JoinHandle<()>> = None;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(&cmd) = words.first() else { continue };
        match cmd {
            "usi" => {
                send("id name TsumeShogi AI");
                send("id author fiss-vinbows");
                print_options();
                send("usiok");
            }
            "isready" => {
                if !priority_note.is_empty() {
                    send(&format!("info string {priority_note}"));
                }
                send("readyok");
            }
            "setoption" => set_option(&mut opts, &words[1..]),
            "usinewgame" | "gameover" | "ponderhit" => {}
            "position" => position = words[1..].iter().map(|s| s.to_string()).collect(),
            "go" => {
                // 前の探索が残っていれば止めて待つ
                stop.store(true, Ordering::Relaxed);
                if let Some(h) = worker.take() {
                    let _ = h.join();
                }
                if words.get(1) != Some(&"mate") {
                    send("bestmove resign");
                    continue;
                }
                // go mate <ミリ秒> ／ go mate infinite（0 も上限なしとして扱う）
                let seconds = match words.get(2) {
                    Some(&"infinite") | None => None,
                    Some(t) => t.parse::<f64>().ok().filter(|&ms| ms > 0.0).map(|ms| ms / 1000.0),
                };
                stop = Arc::new(AtomicBool::new(false));
                let (pos, o, st) = (position.clone(), opts.clone(), stop.clone());
                // 長手数の探索は再帰が深くなるため、大きなスタックのスレッドで実行する
                worker = Some(
                    std::thread::Builder::new()
                        .stack_size(1024 * 1024 * 1024)
                        .spawn(move || {
                            // スレッドの終わりに小さなメモリの使い回しの一覧を返す（go のたびにスレッドを作るため）
                            let _release = tsume_engine::smallalloc::ReleaseOnDrop;
                            go_mate(&pos, &o, seconds, st)
                        })
                        .expect("探索スレッドを起動できません"),
                );
            }
            "stop" => stop.store(true, Ordering::Relaxed),
            "quit" => {
                stop.store(true, Ordering::Relaxed);
                if let Some(h) = worker.take() {
                    let _ = h.join();
                }
                break;
            }
            _ => send(&format!("info string 未対応のコマンド：{cmd}")),
        }
    }
}
