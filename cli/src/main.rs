//! 詰将棋AI コマンドライン版。
//!
//! 使い方：
//!   tsume <問題ファイル.json> [--nodes N] [--seconds S] [--memory-mib M] [--max-depth D]
//!         [--replay-reference] [--json] [--length include|exclude] [--threads N] [--no-solve]
//!         [--verify-work include|exclude]
//! --verify-work：作品検証。reference の主手順を基準手順として、余詰・変同・基準より長い変化・
//!   最善最長の駒余りを調べる（仕様 第11節・第12節）。
//!   tsume <問題ファイル.json> --import-moves <手順.txt>
//!     日本語の手順文字列（「---」行より後ろ、「46龍、54玉、…」）を合法手と照合し、
//!     問題ファイルの reference.tree に主手順として書き込む（探索はしない）。
//!   tsume <問題ファイル.json> --start-ply N --write-position <出力.json>
//!     参考手順を N 手進めた局面を問題ファイルとして書き出す（探索はしない。ブラウザ版での計測用）。
//!
//! --replay-reference：問題ファイルの reference（作意・参考手順）の主手順を合法手として
//!   再生検査する。参考手順は探索には渡さない（仕様 第15節・データ化コード例 第4節）。

use std::process::ExitCode;

// 小さなメモリの確保を使い回す（engine/src/smallalloc.rs）
#[global_allocator]
static ALLOC: tsume_engine::smallalloc::SmallAlloc = tsume_engine::smallalloc::SmallAlloc;

use serde_json::json;
use tsume_engine::notation::{hand_name, line_names};
use tsume_engine::piece::Side;
use tsume_engine::problem::{load_problem, move_from_json, move_to_json, parse_document, MoveJson};
use tsume_engine::solver::{solve, Limits, Status};

struct Args {
    file: String,
    limits: Limits,
    replay: bool,
    json: bool,
    no_solve: bool,
    import_moves: Option<String>,
    /// 参考手順をこの手数だけ進めた局面から探索する（調査用）。
    start_ply: usize,
    /// 手数の検証（攻め方最短・玉方最長）："include"（無駄合い込み）／"exclude"（無駄合い除外）
    length: Option<String>,
    /// 手数の検証に使うスレッド数（0 はコア数）
    threads: usize,
    /// 作品検証（作意の主手順を基準手順にする）："include"／"exclude"
    verify_work: Option<String>,
    /// --start-ply で進めた局面を問題ファイルとして書き出す先（探索はしない。ブラウザ版での計測用）
    write_position: Option<String>,
    /// --length と一緒に使う：品質を優先した速い手順（最短・最長は時間内の確認のみ、単一スレッド）
    quality: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mut file = None;
    let mut limits = Limits::default();
    let mut replay = false;
    let mut json = false;
    let mut no_solve = false;
    let mut import_moves = None;
    let mut start_ply = 0;
    let mut length = None;
    let mut threads = 0usize;
    let mut verify_work = None;
    let mut write_position = None;
    let mut quality = false;
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} の値がありません"));
        match a.as_str() {
            "--nodes" => limits.max_nodes = Some(val("--nodes")?.parse().map_err(|_| "--nodes は整数")?),
            "--seconds" => limits.max_seconds = Some(val("--seconds")?.parse().map_err(|_| "--seconds は数値")?),
            "--memory-mib" => {
                limits.max_memory_mib = Some(val("--memory-mib")?.parse().map_err(|_| "--memory-mib は整数")?)
            }
            "--max-depth" => limits.max_depth = val("--max-depth")?.parse().map_err(|_| "--max-depth は整数")?,
            "--epsilon" => limits.epsilon = val("--epsilon")?.parse().map_err(|_| "--epsilon は数値")?,
            "--progress" => {
                limits.progress = Some(std::sync::Arc::new(|p: &tsume_engine::solver::Progress| {
                    eprintln!(
                        "  探索中：{:>12} 局面  {:>8.1} 秒  {:>7.0} 局面/秒  局面表 {:>10} 件  最大深さ {:>5}  根 pn={} dn={}  整理 {} 回",
                        p.nodes, p.elapsed_seconds, p.nodes as f64 / p.elapsed_seconds.max(1e-9),
                        p.tt_entries, p.max_depth, p.root_pn, p.root_dn, p.gc_count
                    );
                }))
            }
            "--replay-reference" => replay = true,
            "--json" => json = true,
            "--no-solve" => no_solve = true,
            "--length" => length = Some(val("--length")?),
            "--verify-work" => verify_work = Some(val("--verify-work")?),
            "--threads" => threads = val("--threads")?.parse().map_err(|_| "--threads は整数")?,
            "--start-ply" => start_ply = val("--start-ply")?.parse().map_err(|_| "--start-ply は整数")?,
            "--import-moves" => import_moves = Some(val("--import-moves")?),
            "--write-position" => write_position = Some(val("--write-position")?),
            "--quality" => quality = true,
            _ if a.starts_with("--") => return Err(format!("不明なオプション：{a}")),
            _ => file = Some(a),
        }
    }
    Ok(Args {
        file: file.ok_or("問題ファイルを指定してください")?,
        limits,
        replay,
        json,
        no_solve,
        import_moves,
        start_ply,
        length,
        threads,
        verify_work,
        write_position,
        quality,
    })
}

/// reference.tree の主手順（is_main を辿る）を取り出す。
fn reference_main_line(reference: &serde_json::Value) -> Result<Vec<MoveJson>, String> {
    let mut out = Vec::new();
    let mut node = reference.get("tree").ok_or("reference.tree がありません")?;
    loop {
        let children = match node.get("children").and_then(|c| c.as_array()) {
            Some(c) if !c.is_empty() => c,
            _ => break,
        };
        let main = children
            .iter()
            .find(|c| c.get("is_main").and_then(|v| v.as_bool()) == Some(true))
            .ok_or("is_main の付いた手がありません")?;
        let mv: MoveJson = serde_json::from_value(main.get("move").cloned().unwrap_or_default())
            .map_err(|e| format!("参考手順の形式エラー：{e}"))?;
        out.push(mv);
        node = main;
    }
    Ok(out)
}

fn run(args: Args) -> Result<bool, String> {
    let text = std::fs::read_to_string(&args.file)
        .map_err(|e| format!("{} を読み込めません：{e}", args.file))?;
    let doc = parse_document(&text)?;
    let lp = load_problem(&doc.problem)?;
    let ctx = &lp.ctx;

    if let Some(path) = &args.import_moves {
        let t = std::fs::read_to_string(path).map_err(|e| format!("{path} を読み込めません：{e}"))?;
        // 「---」だけの行より後ろが手順（改行は LF／CRLF のどちらでもよい）。
        let lines: Vec<&str> = t.lines().collect();
        let body = match lines.iter().position(|l| l.trim() == "---") {
            Some(i) => lines[i + 1..].join("\n"),
            None => t.clone(),
        };
        let body = body.as_str();
        let line = tsume_engine::movetext::resolve_line(ctx, &lp.position, body)?;
        // 主手順だけの木（各手の children に次の手）を作る。
        let mut side = Side::Attacker;
        let jmoves: Vec<_> = line
            .iter()
            .map(|&m| {
                let j = move_to_json(ctx, side, m);
                side = side.opp();
                j
            })
            .collect();
        let mut tree = json!({"children": []});
        for j in jmoves.iter().rev() {
            tree = json!({"children": [{"is_main": true, "move": j, "children": tree["children"].clone()}]});
        }
        let mut full: serde_json::Value = tsume_engine::problem::parse_json_value(&text)?;
        let published = full["reference"]["published_mate_plies"].clone();
        full["reference"] = json!({
            "status": "imported_main_line_only",
            "imported_from": path,
            "published_mate_plies": published,
            "imported_plies": line.len(),
            "note": "掲載の主手順のみ。掲載・未掲載の変化は含まない。探索には渡さない。",
            "tree": tree,
        });
        std::fs::write(&args.file, serde_json::to_string_pretty(&full).unwrap() + "\n")
            .map_err(|e| format!("{} に書き込めません：{e}", args.file))?;
        println!("{} 手を合法手として照合し、{} の reference に書き込みました", line.len(), args.file);
        return Ok(true);
    }

    if args.replay {
        let line = reference_main_line(&doc.reference)?;
        let mut pos = lp.position.clone();
        let mut moves = Vec::new();
        for (i, j) in line.iter().enumerate() {
            let m = move_from_json(ctx, &mut pos, j).map_err(|e| format!("参考手順 {} 手目：{e}", i + 1))?;
            pos.do_move(ctx, m);
            moves.push(m);
        }
        let mate = pos.side_to_move == Side::Defender && pos.tsume_moves(ctx).is_empty();
        println!("参考手順の再生：{} 手を合法手として再生", moves.len());
        println!("  {}", line_names(ctx, &lp.position, &moves).join(" "));
        println!(
            "  終局：{}（掲載手順の再生であり、玉方の別応手を含む詰みの証明ではありません）",
            if mate { "詰み" } else { "詰みではない" }
        );
    }

    if let Some(rule) = &args.verify_work {
        use tsume_engine::solver::length::{LengthLimits, MudaaiRule};
        use tsume_engine::solver::work::verify_work;
        let rule = match rule.as_str() {
            "include" => MudaaiRule::Include,
            "exclude" => MudaaiRule::Exclude,
            "exclude3" => MudaaiRule::ExcludeAny,
            _ => return Err("--verify-work は include または exclude".into()),
        };
        let jline = reference_main_line(&doc.reference)?;
        let mut pos = lp.position.clone();
        let mut line = Vec::new();
        for (i, j) in jline.iter().enumerate() {
            let m = move_from_json(ctx, &mut pos, j).map_err(|e| format!("基準手順 {} 手目：{e}", i + 1))?;
            pos.do_move(ctx, m);
            line.push(m);
        }
        let mut lim = LengthLimits { max_seconds: args.limits.max_seconds.or(Some(300.0)), ..LengthLimits::default() };
        if let Some(m) = args.limits.max_memory_mib {
            lim.max_memory_mib = m;
        }
        let r = verify_work(ctx, &lp.position, &line, rule, lim);
        println!("作品検証（{}）", rule.describe());
        println!("基準手順：{}手（終局：{}）", r.reference_len, if r.reference_ends_in_mate { "詰み" } else { "詰みではない" });
        for chunk in line_names(ctx, &lp.position, &line).chunks(10) {
            println!("  {}", chunk.join(" "));
        }
        match r.shortest {
            Some(t) => {
                println!("最短手数（攻め方最短・玉方最長）：{t}手");
            }
            None => println!("最短手数：未確認"),
        }
        // 最善・最長の全手順の駒余り（仕様 第12節）
        let show_leftovers = |lo: &tsume_engine::solver::work::Leftovers, from: &tsume_engine::position::Position, indent: &str| {
            println!(
                "{indent}全ての最善・最長手順の駒余り：{}（{}、{} 局面）",
                lo.patterns.iter().map(|p| hand_name(ctx, &p.hand)).collect::<Vec<_>>().join("／"),
                if lo.complete { "列挙完了" } else { "列挙未完了：他のパターンがある可能性" },
                lo.positions
            );
            for p in &lo.patterns {
                println!("{indent}  {}：{}", hand_name(ctx, &p.hand), line_names(ctx, from, &p.line).join(" "));
            }
        };
        if let Some(lo) = &r.shortest_leftovers {
            show_leftovers(lo, &lp.position, "");
        }
        // 分岐局面までの基準手順を進めた局面から、見つかった手順を表示する
        let at = |ply: usize| {
            let mut p = lp.position.clone();
            for &m in &line[..ply] {
                p.do_move(ctx, m);
            }
            p
        };
        if r.findings.is_empty() {
            println!("見つかった事柄：なし");
        }
        for f in &r.findings {
            let p = at(f.ply);
            let mv = f.mv.map(|m| line_names(ctx, &p, &[m]).join("")).unwrap_or_default();
            println!(
                "・{}：{}手目の局面{}{}{}",
                f.kind.describe(),
                f.ply + 1,
                if mv.is_empty() { String::new() } else { format!("で {mv}") },
                f.plies.map_or(String::new(), |n| format!("（分岐から{n}手）")),
                f.hand_left.as_ref().map_or(String::new(), |h| format!("、駒余り：{}", hand_name(ctx, h)))
            );
            if !f.line.is_empty() {
                println!("    {}", line_names(ctx, &p, &f.line).join(" "));
            }
            if let (Some(lo), Some(m)) = (&f.leftovers, f.mv) {
                let mut q = p.clone();
                q.do_move(ctx, m);
                show_leftovers(lo, &q, "    ");
            }
        }
        if r.completed() {
            println!("検査：基準手順の全ての分岐（{} 手）を検査完了", r.checked_moves);
        } else {
            println!(
                "検査：未完了（{}）。調べられなかった分岐 {} 手。見つからなかったことを「なし」とは断定しない",
                r.abort_reason.clone().unwrap_or_else(|| "上限".into()),
                r.unchecked.len()
            );
        }
        if let Some((n, c)) = &r.check {
            println!("探索の判定 {n} 件の検査：{}", c.describe());
        }
        println!("手数は{}。", rule.describe());
        println!("探索局面数：{}　経過：{:.3} 秒", r.nodes, r.elapsed_seconds);
        return Ok(r.completed());
    }

    if args.no_solve {
        return Ok(true);
    }
    let mut root = lp.position.clone();
    if args.start_ply > 0 {
        if args.start_ply % 2 != 0 {
            return Err("--start-ply は偶数（攻め方の手番）で指定してください".into());
        }
        let line = reference_main_line(&doc.reference)?;
        for j in line.iter().take(args.start_ply) {
            let m = move_from_json(ctx, &mut root, j)?;
            root.do_move(ctx, m);
        }
        println!("参考手順 {} 手目までを進めた局面から探索します（調査用）", args.start_ply);
    }
    if let Some(path) = &args.write_position {
        // 盤上の駒と攻め方の持駒を書き出す。玉方の持駒は従来どおり残り全部（総枚数は変わらない）
        let mut full: serde_json::Value = tsume_engine::problem::parse_json_value(&text)?;
        let board: Vec<_> = (0..81u8)
            .filter_map(|sq| {
                root.board[sq as usize].map(|pc| {
                    json!({
                        "square": [tsume_engine::position::sq_file(sq), tsume_engine::position::sq_rank(sq)],
                        "side": tsume_engine::problem::side_name(pc.side),
                        "piece": ctx.kinds[pc.kind as usize].id,
                        "promoted": pc.promoted,
                    })
                })
            })
            .collect();
        let hand: serde_json::Map<String, serde_json::Value> = root.hands[Side::Attacker.idx()]
            .iter()
            .enumerate()
            .filter(|&(_, &n)| n > 0)
            .map(|(k, &n)| (ctx.kinds[k].id.clone(), json!(n)))
            .collect();
        full["problem"]["board"] = json!(board);
        full["problem"]["attacker_hand"] = json!(hand);
        full["reference"] = json!({});
        full["source"]["note"] = json!(format!("{} の参考手順 {} 手目までを進めた局面（計測用に書き出し）", args.file, args.start_ply));
        std::fs::write(path, serde_json::to_string_pretty(&full).unwrap() + "\n")
            .map_err(|e| format!("{path} に書き込めません：{e}"))?;
        println!("{} 手目の局面を {path} に書き出しました", args.start_ply);
        return Ok(true);
    }
    let lp = tsume_engine::problem::LoadedProblem { ctx: lp.ctx, position: root };
    let ctx = &lp.ctx;
    if let Some(rule) = &args.length {
        use tsume_engine::solver::length::{run_parallel, LengthLimits, MudaaiRule};
        let rule = match rule.as_str() {
            "include" => MudaaiRule::Include,
            "exclude" => MudaaiRule::Exclude,
            "exclude3" => MudaaiRule::ExcludeAny,
            _ => return Err("--length は include または exclude".into()),
        };
        let mut lim = LengthLimits { max_seconds: args.limits.max_seconds.or(Some(120.0)), ..LengthLimits::default() };
        if let Some(m) = args.limits.max_memory_mib {
            lim.max_memory_mib = m;
        }
        let threads = if args.threads == 0 {
            std::thread::available_parallelism().map_or(1, |n| n.get())
        } else {
            args.threads
        };
        if args.quality {
            // 二重カウント対策あり・なしの2スレッドで同時に求める（length::quality_portfolio）
            let q = tsume_engine::solver::length::quality_portfolio(ctx, rule, lim, &lp.position, None);
            println!("品質優先の手順（{}、最短・最長は時間内の確認のみ、独立した検査は未実施）", rule.describe());
            if let Some((n, t)) = q.first {
                println!("最初の詰み：{n}手（{t:.3} 秒）");
            }
            match q.plies {
                Some(n) => {
                    println!("結果：{n}手{}", if q.cut_short { "（探索量の枠を過ぎ、残りは小さな枠で仕上げ）" } else { "" });
                    for chunk in line_names(ctx, &lp.position, &q.line).chunks(10) {
                        println!("  {}", chunk.join(" "));
                    }
                }
                None => println!("結果：手順なし（{}）", q.reason.unwrap_or_default()),
            }
            println!("探索局面数：{}　経過：{:.3} 秒", q.nodes, q.elapsed_seconds);
            return Ok(q.plies.is_some());
        }
        let root = lp.position.clone();
        let on_candidate: Box<dyn FnMut(u32, &[tsume_engine::position::Move], f64) + Send> = Box::new(move |n, line, t| {
            // 途中経過：この手数以内に詰むことは確認済み、最短かどうかは未確認
            println!("候補：{n}手以内に詰み（最短は確認中、{t:.1} 秒）");
            for chunk in line_names(ctx, &root, line).chunks(10) {
                println!("  {}", chunk.join(" "));
            }
        });
        let r = run_parallel(ctx, rule, lim, &lp.position, threads, Some(on_candidate));
        println!("手数の検証（攻め方最短・玉方最長、{}）", rule.describe());
        match r.plies {
            Some(n) => {
                println!("結果：{n}手詰（確認済み）{}", if r.ends_with_mudaai { "　※最後は以下無駄合い" } else { "" });
                println!("検査：{}", r.check.as_ref().map_or("未実施（並列の分担側で確定したため）".to_string(), |c| c.describe()));
                for chunk in line_names(ctx, &lp.position, &r.line).chunks(10) {
                    println!("  {}", chunk.join(" "));
                }
            }
            None => {
                println!("結果：最短手数は未確認（{}）", r.reason.unwrap_or_default());
                if let Some(u) = r.upper_bound {
                    println!("確認できた上限：{u}手以内に詰む（手順は候補）");
                    for chunk in line_names(ctx, &lp.position, &r.upper_line).chunks(10) {
                        println!("  {}", chunk.join(" "));
                    }
                }
            }
        }
        println!("探索局面数：{}　経過：{:.3} 秒", r.nodes, r.elapsed_seconds);
        return Ok(r.plies.is_some());
    }
    let r = solve(ctx, &lp.position, &args.limits);
    let names = line_names(ctx, &lp.position, &r.main_line);
    let hand = hand_name(ctx, &r.attacker_hand_at_end);
    if args.json {
        let status = match &r.status {
            Status::Mate => json!({"result":"mate"}),
            Status::NoMate => json!({"result":"no_mate"}),
            Status::Unknown(s) => json!({"result":"unknown","reason":s.describe()}),
        };
        let mut side = Side::Attacker;
        let line: Vec<_> = r
            .main_line
            .iter()
            .map(|&m| {
                let j = move_to_json(ctx, side, m);
                side = side.opp();
                j
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "status": status,
                "main_line": line,
                "main_line_text": names,
                "plies": r.main_line.len(),
                "optimal_length_verified": r.optimal_length_verified,
                "mudaai": "include",
                "proof_nodes": r.proof_nodes,
                "search_nodes": r.nodes,
                "tt_entries": r.tt_entries,
                "elapsed_seconds": r.elapsed_seconds,
            }))
            .unwrap()
        );
    } else {
        match &r.status {
            Status::Mate => {
                println!("結果：詰み確認（証明木を検査済み：{} 局面）", r.proof_nodes);
                println!("手順（{}手・無駄合い込み・最短／最長は未確認）：", r.main_line.len());
                for chunk in names.chunks(10) {
                    println!("  {}", chunk.join(" "));
                }
                println!("表示手順の駒余り（最善・最長未確認）：{hand}");
            }
            Status::NoMate => println!("結果：不詰確認（不詰の証拠を検査済み：{} 局面）", r.proof_nodes),
            Status::Unknown(s) => println!("結果：未解決（{}）", s.describe()),
        }
        println!(
            "探索局面数：{}　局面表：{} 件　経過：{:.3} 秒",
            r.nodes, r.tt_entries, r.elapsed_seconds
        );
    }
    Ok(r.status == Status::Mate || r.status == Status::NoMate)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("エラー：{e}");
            eprintln!("使い方：tsume <問題ファイル.json> [--nodes N] [--seconds S] [--memory-mib M] [--max-depth D] [--epsilon E] [--progress] [--replay-reference] [--json] [--length include|exclude] [--threads N] [--verify-work include|exclude]");
            return ExitCode::from(2);
        }
    };
    // 長手数の探索は再帰が深くなるため、大きなスタックのスレッドで実行する。
    let h = std::thread::Builder::new()
        .stack_size(1024 * 1024 * 1024)
        .spawn(move || run(args))
        .expect("探索スレッドを起動できません");
    match h.join() {
        Ok(Ok(true)) => ExitCode::SUCCESS,
        Ok(Ok(false)) => ExitCode::from(1),
        Ok(Err(e)) => {
            eprintln!("入力エラー：{e}");
            ExitCode::from(3)
        }
        Err(_) => {
            eprintln!("内部エラーが発生しました");
            ExitCode::from(4)
        }
    }
}
