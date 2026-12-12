//! 詰将棋AI WebAssembly 版の入口。
//!
//! JavaScript とは JSON 文字列でやり取りする（wasm-bindgen などの追加の道具を使わない）。
//! 1. alloc で入力用の領域を確保し、UTF-8 の JSON を書き込む
//! 2. check / solve を呼ぶ
//! 3. result_ptr / result_len で結果の JSON を読む
//! 探索中の進行状況は、JavaScript 側の tsume_progress を呼んで知らせる。
//! 停止は Web Worker ごと終了させる。

use std::cell::RefCell;
use std::sync::Arc;

use serde_json::{json, Value};
use tsume_engine::notation::{hand_name, line_names};
use tsume_engine::piece::Side;
use tsume_engine::position::Position;
use tsume_engine::problem::{load_problem, move_from_json, move_to_json, parse_json_value, Document, LoadedProblem, MoveJson};
use tsume_engine::solver::proof::ProofDag;
use tsume_engine::solver::{solve as engine_solve, Limits, Progress, Status};

#[link(wasm_import_module = "env")]
extern "C" {
    fn tsume_progress(nodes: f64, elapsed: f64, tt_entries: f64, max_depth: f64, root_pn: f64, root_dn: f64);
    /// 途中経過の JSON 文字列を JavaScript 側へ渡す（手数の検証の候補手順）。
    fn tsume_candidate(ptr: *const u8, len: usize);
}

/// 直前に解いた問題と、その検査済みの証明（変化手順の表示に使う）。
struct Session {
    lp: LoadedProblem,
    dag: Arc<ProofDag>,
}

thread_local! {
    static RESULT: RefCell<Vec<u8>> = RefCell::new(Vec::new());
    static SESSION: RefCell<Option<Session>> = RefCell::new(None);
}

#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// alloc で確保した領域と長さを渡すこと。
#[no_mangle]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len));
}

#[no_mangle]
pub extern "C" fn result_ptr() -> *const u8 {
    RESULT.with(|r| r.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn result_len() -> usize {
    RESULT.with(|r| r.borrow().len())
}

fn set_result(v: Value) {
    RESULT.with(|r| *r.borrow_mut() = v.to_string().into_bytes());
}

unsafe fn input(ptr: *const u8, len: usize) -> Result<Value, String> {
    let bytes = std::slice::from_raw_parts(ptr, len);
    let text = std::str::from_utf8(bytes).map_err(|_| "入力が UTF-8 ではありません".to_string())?;
    parse_json_value(text)
}

fn document_of(v: &Value) -> Result<Document, String> {
    let d: Document = serde_json::from_value(v.clone()).map_err(|e| format!("問題ファイルの形式エラー：{e}"))?;
    if d.format != "tsume-project" || d.format_version != 1 {
        return Err("format / format_version が未対応です".into());
    }
    Ok(d)
}

/// 問題を検査し、玉方の持ち駒（自動算出）と駒の表示文字を返す。
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn check(ptr: *const u8, len: usize) {
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let d = document_of(&v)?;
        let lp = load_problem(&d.problem)?;
        let ctx = &lp.ctx;
        let kinds: Vec<Value> = ctx
            .kinds
            .iter()
            .map(|k| json!({"id": k.id, "name": k.name, "symbol": k.symbol,
                "promoted_symbol": k.promoted_symbol, "can_promote": k.can_promote()}))
            .collect();
        let dh: serde_json::Map<String, Value> = lp.position.hands[Side::Defender.idx()]
            .iter()
            .enumerate()
            .filter(|(_, &c)| c > 0)
            .map(|(k, &c)| (ctx.kinds[k].id.clone(), json!(c)))
            .collect();
        Ok(json!({"ok": true, "kinds": kinds, "defender_hand": dh,
            "defender_hand_text": hand_name(ctx, &lp.position.hands[Side::Defender.idx()])}))
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 問題を解く。入力：{"document": 問題, "limits": {"seconds", "memory_mib", "nodes"}}
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn solve(ptr: *const u8, len: usize) {
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let d = document_of(&v["document"])?;
        let lp = load_problem(&d.problem)?;
        let ctx = &lp.ctx;
        let lim = &v["limits"];
        let limits = Limits {
            max_seconds: lim["seconds"].as_f64(),
            max_memory_mib: lim["memory_mib"].as_u64(),
            max_nodes: lim["nodes"].as_u64(),
            progress: Some(Arc::new(|p: &Progress| {
                tsume_progress(
                    p.nodes as f64,
                    p.elapsed_seconds,
                    p.tt_entries as f64,
                    p.max_depth as f64,
                    p.root_pn as f64,
                    p.root_dn as f64,
                )
            })),
            ..Limits::default()
        };
        SESSION.with(|s| *s.borrow_mut() = None);
        let r = engine_solve(ctx, &lp.position, &limits);
        let (status, reason) = match &r.status {
            Status::Mate => ("mate", None),
            Status::NoMate => ("no_mate", None),
            Status::Unknown(s) => ("unknown", Some(s.describe())),
        };
        let mut side = Side::Attacker;
        let line: Vec<Value> = r
            .main_line
            .iter()
            .map(|&m| {
                let j = move_to_json(ctx, side, m);
                side = side.opp();
                serde_json::to_value(j).unwrap()
            })
            .collect();
        let can_vary = r.proof.is_some();
        let out = json!({
            "ok": true,
            "variations_available": can_vary,
            "status": status,
            "reason": reason,
            "main_line": line,
            "main_line_text": line_names(ctx, &lp.position, &r.main_line),
            "plies": r.main_line.len(),
            "end_hand_text": hand_name(ctx, &r.attacker_hand_at_end),
            "optimal_length_verified": r.optimal_length_verified,
            "proof_nodes": r.proof_nodes,
            "nodes": r.nodes,
            "elapsed_seconds": r.elapsed_seconds,
            "tt_entries": r.tt_entries,
        });
        if let Some(dag) = r.proof.clone() {
            SESSION.with(|s| *s.borrow_mut() = Some(Session { lp, dag }));
        }
        Ok(out)
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 手順の続きを証明から取り出す。
/// 入力：{"prefix": [初形からの指し手（玉方の応手で終わってよい）]}
/// 出力：初形からの全手順（prefix＋続き）、各手の表記、玉方の手番ごとの応手一覧と残り手数。
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn variation(ptr: *const u8, len: usize) {
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let prefix: Vec<MoveJson> = serde_json::from_value(v["prefix"].clone())
            .map_err(|e| format!("指し手の形式エラー：{e}"))?;
        SESSION.with(|s| {
            let s = s.borrow();
            let sess = s.as_ref().ok_or("解答がありません。先に解いてください。")?;
            let ctx = &sess.lp.ctx;
            let root = &sess.lp.position;
            // prefix を再生し、続きを証明から取り出す
            let mut pos: Position = root.clone();
            let mut line = Vec::new();
            for j in &prefix {
                let m = move_from_json(ctx, &mut pos, j)?;
                pos.do_move(ctx, m);
                line.push(m);
            }
            line.extend(sess.dag.main_line(ctx, &mut pos));
            let mate = pos.side_to_move == Side::Defender && pos.tsume_moves(ctx).is_empty();
            let end_hand = hand_name(ctx, &pos.hands[Side::Attacker.idx()]);
            // 玉方の手番ごとの応手一覧
            let mut p = root.clone();
            let mut alts = Vec::new();
            let mut side = Side::Attacker;
            let mut moves_json = Vec::new();
            for (i, &m) in line.iter().enumerate() {
                if side == Side::Defender {
                    let names_ctx = p.clone();
                    let list: Vec<Value> = sess
                        .dag
                        .replies(ctx, &mut p)
                        .into_iter()
                        .map(|(rm, l)| {
                            json!({
                                "move": move_to_json(ctx, side, rm),
                                "text": tsume_engine::notation::move_name(ctx, &names_ctx, rm, line.get(i.wrapping_sub(1)).map(|x| x.to)),
                                "remaining": l,
                                "total": l.map(|l| i as u32 + 1 + l),
                                "chosen": rm == m,
                            })
                        })
                        .collect();
                    alts.push(json!({"ply": i + 1, "replies": list}));
                }
                moves_json.push(serde_json::to_value(move_to_json(ctx, side, m)).unwrap());
                p.do_move(ctx, m);
                side = side.opp();
            }
            Ok(json!({
                "ok": true,
                "main_line": moves_json,
                "main_line_text": line_names(ctx, root, &line),
                "plies": line.len(),
                "mate": mate,
                "end_hand_text": end_hand,
                "alternatives": alts,
            }))
        })
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 手順（作意など）を初形から合法手として再生する。探索はしない。
/// 入力：{"document": 問題, "moves": [指し手]}
/// 出力：合法に再生できた手数、最初の違法手の理由、各手の表記、
///       最終局面の手番・詰みかどうか・合法手の一覧（攻め方は王手のみ）。
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn replay(ptr: *const u8, len: usize) {
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let d = document_of(&v["document"])?;
        let lp = load_problem(&d.problem)?;
        let ctx = &lp.ctx;
        let moves: Vec<MoveJson> =
            serde_json::from_value(v["moves"].clone()).map_err(|e| format!("指し手の形式エラー：{e}"))?;
        let mut pos = lp.position.clone();
        let mut played = Vec::new();
        let mut error = Value::Null;
        for (i, j) in moves.iter().enumerate() {
            match move_from_json(ctx, &mut pos, j) {
                Ok(m) => {
                    pos.do_move(ctx, m);
                    played.push(m);
                }
                Err(e) => {
                    error = json!(format!("{}手目：{e}", i + 1));
                    break;
                }
            }
        }
        let side = pos.side_to_move;
        let prev = played.last().map(|m| m.to);
        let legal: Vec<Value> = pos
            .tsume_moves(ctx)
            .into_iter()
            .map(|m| json!({"move": move_to_json(ctx, side, m),
                "text": tsume_engine::notation::move_name(ctx, &pos, m, prev)}))
            .collect();
        let mate = side == Side::Defender && legal.is_empty();
        // 以下無駄合い：応手はあるが全て無駄合い（基準 v2）の合駒（無駄合いを除く規則でだけ詰み）
        let mate_mudaai = !mate && error.is_null() && tsume_engine::solver::work::ends_with_mudaai_only(ctx, &pos);
        Ok(json!({
            "mate_mudaai": mate_mudaai,
            "ok": true,
            "played": played.len(),
            "error": error,
            "texts": line_names(ctx, &lp.position, &played),
            "side": if side == Side::Attacker { "attacker" } else { "defender" },
            "mate": mate,
            "no_check": side == Side::Attacker && legal.is_empty(),
            "legal": legal,
            "end_hand_text": hand_name(ctx, &pos.hands[Side::Attacker.idx()]),
        }))
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 手数の検証（攻め方最短・玉方最長）。探索とは別に実行する作品検証の機能。
/// 入力：{"document": 問題, "rule": "exclude" | "exclude3" | "include", "seconds": 上限秒数}
/// （exclude3 は無駄合いの基準 v3・試作）
/// 出力：確認できた手数と手順、または未確認の理由。
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn verify_length(ptr: *const u8, len: usize) {
    use tsume_engine::solver::length::{LengthLimits, LengthSearch};
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let d = document_of(&v["document"])?;
        let lp = load_problem(&d.problem)?;
        let ctx = &lp.ctx;
        let rule = rule_of(&v);
        let limits = LengthLimits { max_seconds: v["seconds"].as_f64().or(Some(120.0)), ..LengthLimits::default() };
        let mut ls = LengthSearch::new(ctx, rule, limits);
        let root = lp.position.clone();
        ls.on_candidate = Some(Box::new(move |n, line, t| {
            // この手数以内に詰むことは確認済み。最短かどうかは確認中。
            let mut end = root.clone();
            for &m in line {
                end.do_move(ctx, m);
            }
            let text = json!({
                "end_hand_text": hand_name(ctx, &end.hands[Side::Attacker.idx()]),
                "plies": n,
                "main_line": line_json(ctx, line),
                "main_line_text": line_names(ctx, &root, line),
                "elapsed_seconds": t,
            })
            .to_string();
            unsafe { tsume_candidate(text.as_ptr(), text.len()) };
        }));
        let res = ls.run(&lp.position);
        let mut side = Side::Attacker;
        let line: Vec<Value> = res
            .line
            .iter()
            .map(|&m| {
                let j = move_to_json(ctx, side, m);
                side = side.opp();
                serde_json::to_value(j).unwrap()
            })
            .collect();
        let mut end = lp.position.clone();
        for &m in &res.line {
            end.do_move(ctx, m);
        }
        Ok(json!({
            "ok": true,
            "rule": rule.describe(),
            "plies": res.plies,
            "reason": res.reason,
            "main_line": line,
            "main_line_text": line_names(ctx, &lp.position, &res.line),
            "ends_with_mudaai": res.ends_with_mudaai,
            "check_text": res.check.as_ref().map(|c| c.describe()),
            "check_ok": matches!(res.check, Some(tsume_engine::solver::lencheck::CheckOutcome::Verified(_))),
            "check_failed": matches!(res.check, Some(tsume_engine::solver::lencheck::CheckOutcome::Failed(_))),
            "upper_bound": res.upper_bound,
            "upper_line": line_json(ctx, &res.upper_line),
            "upper_line_text": line_names(ctx, &lp.position, &res.upper_line),
            "end_hand_text": hand_name(ctx, &end.hands[Side::Attacker.idx()]),
            "nodes": res.nodes,
            "elapsed_seconds": res.elapsed_seconds,
        }))
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 入力の "rule"（"include" ／ "exclude3" ／ それ以外は "exclude"）を無駄合いの規則にする。
fn rule_of(v: &Value) -> tsume_engine::solver::length::MudaaiRule {
    use tsume_engine::solver::length::MudaaiRule;
    match v["rule"].as_str().unwrap_or("exclude") {
        "include" => MudaaiRule::Include,
        "exclude3" => MudaaiRule::ExcludeAny,
        _ => MudaaiRule::Exclude,
    }
}

/// 品質優先の手順（USI 版の ReturnMode=Quality と同じ）。最初の詰みの後、探索量の枠の中で手順を磨き、
/// 玉方が確かめた範囲で最も長く逃れる応手を選んだ手順を返す。最短・最長は保証せず、独立した検査も行わない。
/// WebAssembly は1スレッドなので、二重カウント対策あり・なしは画面側が2つの Worker で同時に呼んで速い方を使う。
/// 入力：{"document": 問題, "rule": "exclude" | "exclude3" | "include", "seconds": 上限秒数, "dc": 二重カウント対策を使うか,
///        "memory_mib": メモリ上限（省略可）}
/// 出力：手数と手順（plies が null なら手順なし、reason に理由）。最初の詰みは tsume_candidate で知らせる。
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn quality_length(ptr: *const u8, len: usize) {
    use tsume_engine::solver::length::{LengthLimits, LengthSearch};
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let d = document_of(&v["document"])?;
        let lp = load_problem(&d.problem)?;
        let ctx = &lp.ctx;
        let rule = rule_of(&v);
        let mut limits = LengthLimits { max_seconds: v["seconds"].as_f64().or(Some(120.0)), ..LengthLimits::default() };
        // メモリ上限（MiB、省略時はエンジンの既定）。2つの Worker で同時に動かすので、合計はこの2倍になる
        if let Some(m) = v["memory_mib"].as_u64() {
            limits.max_memory_mib = m.max(16);
        }
        let mut ls = LengthSearch::new(ctx, rule, limits);
        ls.q_dc = Some(v["dc"].as_bool().unwrap_or(true));
        let root = lp.position.clone();
        ls.on_candidate = Some(Box::new(move |n, line, t| {
            // 最初の詰み（手順は記録から組み立てた候補）
            let mut end = root.clone();
            for &m in line {
                end.do_move(ctx, m);
            }
            let text = json!({
                "end_hand_text": hand_name(ctx, &end.hands[Side::Attacker.idx()]),
                "plies": n,
                "main_line": line_json(ctx, line),
                "main_line_text": line_names(ctx, &root, line),
                "elapsed_seconds": t,
                "first_mate": true,
            })
            .to_string();
            unsafe { tsume_candidate(text.as_ptr(), text.len()) };
        }));
        let q = ls.quality(&lp.position);
        let mut end = lp.position.clone();
        for &m in &q.line {
            end.do_move(ctx, m);
        }
        let ok_line = q.plies.is_some() && !q.line.is_empty();
        Ok(json!({
            "ok": true,
            "quality": true,
            "rule": rule.describe(),
            "plies": if ok_line { Some(q.line.len()) } else { None },
            "reason": if ok_line { None } else { Some(q.reason.clone().unwrap_or_else(|| "手順が得られません".into())) },
            "main_line": line_json(ctx, &q.line),
            "main_line_text": line_names(ctx, &lp.position, &q.line),
            "cut_short": q.cut_short,
            "first_plies": q.first.map(|f| f.0),
            "first_seconds": q.first.map(|f| f.1),
            "dc": v["dc"].as_bool().unwrap_or(true),
            "end_hand_text": hand_name(ctx, &end.hands[Side::Attacker.idx()]),
            "nodes": q.nodes,
            "elapsed_seconds": q.elapsed_seconds,
        }))
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 手順を JSON の配列にする（先手＝攻め方から交互）。
fn line_json(ctx: &tsume_engine::position::Ctx, line: &[tsume_engine::position::Move]) -> Vec<Value> {
    let mut side = Side::Attacker;
    line.iter()
        .map(|&m| {
            let j = move_to_json(ctx, side, m);
            side = side.opp();
            serde_json::to_value(j).unwrap()
        })
        .collect()
}

/// 作品検証（仕様 第11節・第12節）：作意（基準手順）に沿って余詰・変同・基準より長い変化・
/// 最善最長の駒余りを調べる。
/// 入力：{"document": 問題, "moves": 基準手順（指し手の配列）, "rule": "exclude" | "include", "seconds": 上限秒数}
/// 出力：見つかった事柄（分岐の局面・指し手・手順・手数・駒余り）と、検査の完了／未完了。
/// # Safety
/// alloc で確保し書き込んだ領域を渡すこと。
#[no_mangle]
pub unsafe extern "C" fn verify_work(ptr: *const u8, len: usize) {
    use tsume_engine::solver::length::{LengthLimits, MudaaiRule};
    let r = (|| -> Result<Value, String> {
        let v = input(ptr, len)?;
        let d = document_of(&v["document"])?;
        let lp = load_problem(&d.problem)?;
        let ctx = &lp.ctx;
        let rule = match v["rule"].as_str().unwrap_or("exclude") {
            "include" => MudaaiRule::Include,
            _ => MudaaiRule::Exclude,
        };
        let jmoves: Vec<MoveJson> =
            serde_json::from_value(v["moves"].clone()).map_err(|e| format!("指し手の形式エラー：{e}"))?;
        let mut pos = lp.position.clone();
        let mut line = Vec::new();
        for (i, j) in jmoves.iter().enumerate() {
            let m = move_from_json(ctx, &mut pos, j).map_err(|e| format!("作意 {}手目：{e}", i + 1))?;
            pos.do_move(ctx, m);
            line.push(m);
        }
        if line.is_empty() {
            return Err("作意が登録されていません".into());
        }
        let limits = LengthLimits { max_seconds: v["seconds"].as_f64().or(Some(300.0)), ..LengthLimits::default() };
        let rep = tsume_engine::solver::work::verify_work(ctx, &lp.position, &line, rule, limits);
        let findings: Vec<Value> = rep
            .findings
            .iter()
            .map(|f| {
                // 初形から分岐までの作意＋分岐からの手順（再生用）
                let mut full: Vec<_> = line[..f.ply].to_vec();
                let mut at = lp.position.clone();
                for &m in &line[..f.ply] {
                    at.do_move(ctx, m);
                }
                full.extend(f.line.iter().copied());
                let mv_text = f.mv.map(|m| line_names(ctx, &at, &[m]).join("")).unwrap_or_default();
                let leftovers = f.leftovers.as_ref().map(|lo| {
                    let mut q = at.clone();
                    if let Some(m) = f.mv {
                        q.do_move(ctx, m);
                    }
                    leftovers_json(ctx, lo, &lp.position, &q, &full[..f.ply + 1])
                });
                json!({
                    "leftovers": leftovers,
                    "kind": format!("{:?}", f.kind),
                    "kind_text": f.kind.describe(),
                    "ply": f.ply,
                    "move_text": mv_text,
                    "plies": f.plies,
                    "hand_text": f.hand_left.as_ref().map(|h| hand_name(ctx, h)),
                    "line_text": line_names(ctx, &at, &f.line),
                    "full_line": line_json(ctx, &full),
                    "full_line_text": line_names(ctx, &lp.position, &full),
                })
            })
            .collect();
        Ok(json!({
            "ok": true,
            "rule": rule.describe(),
            "reference_len": rep.reference_len,
            "reference_ends_in_mate": rep.reference_ends_in_mate,
            "shortest": rep.shortest,
            "shortest_line": line_json(ctx, &rep.shortest_line),
            "shortest_line_text": line_names(ctx, &lp.position, &rep.shortest_line),
            "shortest_hand_text": rep.shortest_hand_left.as_ref().map(|h| hand_name(ctx, h)),
            "shortest_leftovers": rep.shortest_leftovers.as_ref().map(|lo| leftovers_json(ctx, lo, &lp.position, &lp.position, &[])),
            "findings": findings,
            "unchecked": rep.unchecked.len(),
            "checked_moves": rep.checked_moves,
            "completed": rep.completed(),
            "abort_reason": rep.abort_reason,
            // 探索の判定の独立した検査（判定の数、結果の説明、検査済みか、不一致か）
            "check_count": rep.check.as_ref().map(|c| c.0),
            "check_text": rep.check.as_ref().map(|c| c.1.describe()),
            "check_ok": matches!(rep.check, Some((_, tsume_engine::solver::lencheck::CheckOutcome::Verified(_)))),
            "check_failed": matches!(rep.check, Some((_, tsume_engine::solver::lencheck::CheckOutcome::Failed(_)))),
            "nodes": rep.nodes,
            "elapsed_seconds": rep.elapsed_seconds,
        }))
    })();
    set_result(r.unwrap_or_else(|e| json!({"ok": false, "error": e})));
}

/// 駒余りの列挙結果を JSON にする。from は列挙を始めた局面、prefix は初形 initial から from までの手順
/// （再生用に、初形からの手順を付ける）。
fn leftovers_json(
    ctx: &tsume_engine::position::Ctx,
    lo: &tsume_engine::solver::work::Leftovers,
    initial: &Position,
    from: &Position,
    prefix: &[tsume_engine::position::Move],
) -> Value {
    let patterns: Vec<Value> = lo
        .patterns
        .iter()
        .map(|pt| {
            let mut full: Vec<_> = prefix.to_vec();
            full.extend(pt.line.iter().copied());
            json!({
                "hand_text": hand_name(ctx, &pt.hand),
                "none_left": pt.hand.iter().all(|&c| c == 0),
                "line_text": line_names(ctx, from, &pt.line),
                "full_line": line_json(ctx, &full),
                "full_line_text": line_names(ctx, initial, &full),
            })
        })
        .collect();
    json!({"complete": lo.complete, "positions": lo.positions, "patterns": patterns})
}
