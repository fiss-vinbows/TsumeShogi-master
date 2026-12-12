//! エンジンの検証テスト。
//! 問題は手で正解を確認できる短手数のものに限る（文献の作品は problems/ 側で扱う）。

use serde_json::{json, Value};

use crate::notation::line_names;
use crate::piece::Side;
use crate::position::*;
use crate::problem::*;
use crate::solver::{reference, solve, Limits, Status};

/// 盤上の駒：(筋, 段, 所属, 駒, 成り)
type B<'a> = (u8, u8, &'a str, &'a str, bool);

fn queen() -> Value {
    json!({"id":"custom.queen","name":"クイーン","symbol":"妃","promotion_to":null,
      "captured_as":"custom.queen","can_drop":true,"movement":[
        {"type":"ray","directions":[[0,1],[0,-1],[1,0],[-1,0],[1,1],[-1,1],[1,-1],[-1,-1]],
         "purpose":"both"}]})
}

fn cannon() -> Value {
    json!({"id":"custom.cannon","name":"砲","symbol":"砲","promotion_to":null,
      "captured_as":"custom.cannon","can_drop":true,"movement":[
        {"type":"ray","directions":[[0,1],[0,-1],[1,0],[-1,0]],"purpose":"quiet",
         "intervening_pieces":{"exact_count":0,"owner":"either"}},
        {"type":"ray","directions":[[0,1],[0,-1],[1,0],[-1,0]],"purpose":"capture",
         "intervening_pieces":{"exact_count":1,"owner":"either"}}]})
}

/// 前に1マスだけ進める独自駒（行き所なしの検査用）。
fn forward_step() -> Value {
    json!({"id":"custom.step","name":"前進駒","symbol":"進","promotion_to":null,
      "captured_as":"custom.step","can_drop":true,"movement":[
        {"type":"leap","offsets":[[0,1]],"purpose":"both"}]})
}

fn doc(board: &[B], hand: &[(&str, i64)], attacker_king: bool, customs: Vec<Value>, inv: Value) -> String {
    let board: Vec<Value> = board
        .iter()
        .map(|&(f, r, s, p, pr)| json!({"square":[f,r],"side":s,"piece":p,"promoted":pr}))
        .collect();
    let hand: serde_json::Map<String, Value> =
        hand.iter().map(|&(k, v)| (k.to_string(), json!(v))).collect();
    json!({
      "format":"tsume-project","format_version":1,
      "problem":{
        "rules":{"id":"standard-tsume-with-custom-pieces","version":1,"board_size":[9,9],
          "turn":"attacker","attacker_king":attacker_king,"continuous_check":true,
          "pawn_drop_mate":"forbidden","dead_end_move_or_drop":"forbidden",
          "repetition":"not_mate","mudaai":"include","defender_hand":"remaining_inventory"},
        "standard_piece_set":"shogi-standard-v1",
        "custom_pieces":customs,"custom_inventory":inv,
        "board":board,"attacker_hand":hand}
    })
    .to_string()
}

fn load(text: &str) -> LoadedProblem {
    let d = parse_document(text).expect("形式エラー");
    load_problem(&d.problem).expect("問題エラー")
}

fn load_err(text: &str) -> String {
    let d = parse_document(text).expect("形式エラー");
    match load_problem(&d.problem) {
        Ok(_) => panic!("エラーになるはずの問題が読み込めました"),
        Err(e) => e,
    }
}

fn limits() -> Limits {
    Limits {
        max_nodes: Some(2_000_000),
        ..Limits::default()
    }
}

fn names(lp: &LoadedProblem, line: &[Move]) -> Vec<String> {
    line_names(&lp.ctx, &lp.position, line)
}

#[test]
fn atama_kin_1te() {
    // 頭金：玉5一、攻め方の歩5三、持ち駒金 → ▲5二金打で詰み
    let lp = load(&doc(
        &[(5, 1, "defender", "king", false), (5, 3, "attacker", "pawn", false)],
        &[("gold", 1)],
        false,
        vec![],
        json!({}),
    ));
    let r = solve(&lp.ctx, &lp.position, &limits());
    assert_eq!(r.status, Status::Mate);
    assert_eq!(names(&lp, &r.main_line), vec!["▲５二金打"]);
    assert_eq!(reference::mate_length(&lp.ctx, &lp.position, 5), Some(1));
    assert!(r.attacker_hand_at_end.iter().all(|&c| c == 0));
}

#[test]
fn defender_hand_is_remaining_inventory() {
    let lp = load(&doc(
        &[(5, 1, "defender", "king", false), (5, 3, "attacker", "pawn", true)],
        &[("gold", 1), ("pawn", 2)],
        false,
        vec![],
        json!({}),
    ));
    let h = &lp.position.hands[Side::Defender.idx()];
    // 歩18 − 盤上と金(成駒も元の種類)1 − 持ち駒2 = 15、金4−1=3、玉は持ち駒にしない
    assert_eq!(h[crate::piece::PAWN as usize], 15);
    assert_eq!(h[crate::piece::GOLD as usize], 3);
    assert_eq!(h[crate::piece::ROOK as usize], 2);
    assert_eq!(h[crate::piece::KING as usize], 0);
}

#[test]
fn single_gold_cannot_mate() {
    let lp = load(&doc(&[(5, 1, "defender", "king", false)], &[("gold", 1)], false, vec![], json!({})));
    let r = solve(&lp.ctx, &lp.position, &limits());
    assert_eq!(r.status, Status::NoMate, "{:?}", r.status);
    assert_eq!(reference::mate_length(&lp.ctx, &lp.position, 5), None);
}

/// 打歩詰めの局面：玉1一、玉方の桂2一、攻め方の金2三、持ち駒歩。
/// ▲1二歩打は金が1二・2二に利くため詰みとなり、打歩詰めで禁手。
fn uchifuzume_board() -> Vec<B<'static>> {
    vec![
        (1, 1, "defender", "king", false),
        (2, 1, "defender", "knight", false),
        (2, 3, "attacker", "gold", false),
    ]
}

#[test]
fn uchifuzume_is_illegal() {
    let mut lp = load(&doc(&uchifuzume_board(), &[("pawn", 1)], false, vec![], json!({})));
    let drop = Move { from: None, to: make_sq(1, 2), kind: crate::piece::PAWN, promote: false };
    assert!(!lp.position.legal_moves(&lp.ctx).contains(&drop), "打歩詰めが合法手になっています");
    let r = solve(&lp.ctx, &lp.position, &limits());
    assert_ne!(r.status, Status::Mate);
}

#[test]
fn pawn_drop_check_not_mate_is_legal() {
    // 金を外すと玉が1二の歩を取れるので、歩打ちは打歩詰めではなく合法。
    let mut board = uchifuzume_board();
    board.retain(|b| b.3 != "gold");
    let mut lp = load(&doc(&board, &[("pawn", 1)], false, vec![], json!({})));
    let drop = Move { from: None, to: make_sq(1, 2), kind: crate::piece::PAWN, promote: false };
    assert!(lp.position.legal_moves(&lp.ctx).contains(&drop));
}

#[test]
fn nifu_and_dead_end_drops() {
    let mut lp = load(&doc(
        &[(5, 1, "defender", "king", false), (3, 5, "attacker", "pawn", false)],
        &[("pawn", 1), ("knight", 1), ("lance", 1)],
        false,
        vec![],
        json!({}),
    ));
    let ms = lp.position.legal_moves(&lp.ctx);
    let drops_to = |kind, f, r| ms.contains(&Move { from: None, to: make_sq(f, r), kind, promote: false });
    use crate::piece::*;
    assert!(!drops_to(PAWN, 3, 7), "二歩");
    assert!(drops_to(PAWN, 4, 7));
    assert!(!drops_to(PAWN, 4, 1), "歩の行き所なし");
    assert!(!drops_to(LANCE, 4, 1), "香の行き所なし");
    assert!(!drops_to(KNIGHT, 4, 2), "桂の行き所なし");
    assert!(drops_to(KNIGHT, 4, 3));
}

#[test]
fn forced_promotion_of_pawn() {
    // 歩が1段目へ進む手は成りのみ。
    let mut lp = load(&doc(
        &[(5, 5, "defender", "king", false), (1, 2, "attacker", "pawn", false)],
        &[],
        false,
        vec![],
        json!({}),
    ));
    let ms = lp.position.legal_moves(&lp.ctx);
    let from = Some(make_sq(1, 2));
    let to = make_sq(1, 1);
    assert!(ms.contains(&Move { from, to, kind: crate::piece::PAWN, promote: true }));
    assert!(!ms.contains(&Move { from, to, kind: crate::piece::PAWN, promote: false }));
}

#[test]
fn queen_1te() {
    // 玉5一、歩5三、持ち駒妃 → ▲5二妃打で詰み
    let lp = load(&doc(
        &[(5, 1, "defender", "king", false), (5, 3, "attacker", "pawn", false)],
        &[("custom.queen", 1)],
        false,
        vec![queen()],
        json!({"custom.queen": 2}),
    ));
    // 妃2枚のうち1枚が攻め方の持ち駒、残り1枚は玉方の持ち駒
    assert_eq!(lp.position.hands[1][crate::piece::STANDARD_KIND_COUNT], 1);
    let r = solve(&lp.ctx, &lp.position, &limits());
    assert_eq!(r.status, Status::Mate);
    assert_eq!(r.main_line.len(), 1);
    assert_eq!(names(&lp, &r.main_line), vec!["▲５二妃打"]);
}

#[test]
fn cannon_attacks_need_one_screen() {
    // 砲は間に1枚（5五の歩）を挟んで5一の玉に利く。攻め方の手番で王手がかかっている局面は不正。
    let e = load_err(&doc(
        &[
            (5, 1, "defender", "king", false),
            (5, 9, "attacker", "custom.cannon", false),
            (5, 5, "attacker", "pawn", false),
        ],
        &[],
        false,
        vec![cannon()],
        json!({"custom.cannon": 2}),
    ));
    assert!(e.contains("王手"), "{e}");
}

#[test]
fn cannon_screen_count() {
    let mut lp = load(&doc(
        &[
            (1, 1, "defender", "king", false),
            (5, 9, "attacker", "custom.cannon", false),
            (5, 5, "attacker", "pawn", false),
            (5, 2, "defender", "gold", false),
            (5, 3, "defender", "silver", false),
        ],
        &[],
        false,
        vec![cannon()],
        json!({"custom.cannon": 2}),
    ));
    let pos = &lp.position;
    // 間の駒が1枚：5三の銀は取れる。2枚：5二の金は取れない。0枚：5六の空きマスへは移動できる。
    assert!(pos.is_attacked(&lp.ctx, make_sq(5, 3), Side::Attacker));
    assert!(!pos.is_attacked(&lp.ctx, make_sq(5, 2), Side::Attacker));
    let ms = lp.position.legal_moves(&lp.ctx);
    let k = crate::piece::STANDARD_KIND_COUNT as u8;
    let mv = |r| Move { from: Some(make_sq(5, 9)), to: make_sq(5, r), kind: k, promote: false };
    assert!(ms.contains(&mv(6)));
    assert!(ms.contains(&mv(3)));
    assert!(!ms.contains(&mv(5)) && !ms.contains(&mv(4)) && !ms.contains(&mv(2)));
}

#[test]
fn custom_piece_dead_end() {
    let mut lp = load(&doc(
        &[(9, 9, "defender", "king", false)],
        &[("custom.step", 1)],
        false,
        vec![forward_step()],
        json!({"custom.step": 1}),
    ));
    let k = crate::piece::STANDARD_KIND_COUNT as u8;
    let ms = lp.position.legal_moves(&lp.ctx);
    assert!(!ms.contains(&Move { from: None, to: make_sq(5, 1), kind: k, promote: false }));
    assert!(ms.contains(&Move { from: None, to: make_sq(5, 2), kind: k, promote: false }));
    // 盤上の配置も行き所なしならエラー
    let e = load_err(&doc(
        &[(9, 9, "defender", "king", false), (5, 1, "attacker", "custom.step", false)],
        &[],
        false,
        vec![forward_step()],
        json!({"custom.step": 1}),
    ));
    assert!(e.contains("行き所"), "{e}");
}

#[test]
fn input_errors() {
    assert!(load_err(&doc(&[], &[], false, vec![], json!({}))).contains("玉方の玉"));
    assert!(load_err(&doc(
        &[(5, 1, "defender", "king", false)],
        &[("gold", 5)],
        false,
        vec![],
        json!({})
    ))
    .contains("総枚数"));
    assert!(load_err(&doc(
        &[(5, 1, "defender", "king", false)],
        &[],
        true,
        vec![],
        json!({})
    ))
    .contains("攻め方の玉"));
}

#[test]
fn double_king_attacker_must_keep_own_king_safe() {
    // 双玉：攻め方の玉9九が玉方の香9一に狙われている。9八の攻め方の金は動かせない（ピン）。
    let mut lp = load(&doc(
        &[
            (5, 1, "defender", "king", false),
            (9, 1, "defender", "lance", false),
            (9, 9, "attacker", "king", false),
            (9, 8, "attacker", "gold", false),
        ],
        &[],
        true,
        vec![],
        json!({}),
    ));
    let ms = lp.position.legal_moves(&lp.ctx);
    assert!(ms.iter().all(|m| m.from != Some(make_sq(9, 8)) || m.to == make_sq(9, 7)),
        "ピンされた金が筋を外れています");
}

#[test]
fn key_restored_after_undo() {
    let mut lp = load(&doc(
        &[(5, 1, "defender", "king", false), (5, 3, "attacker", "pawn", false), (2, 2, "attacker", "bishop", false)],
        &[("gold", 1), ("rook", 1)],
        false,
        vec![],
        json!({}),
    ));
    let ctx = &lp.ctx;
    let before = lp.position.clone();
    for m in lp.position.legal_moves(ctx) {
        let u = lp.position.do_move(ctx, m);
        assert_eq!(lp.position.key, lp.position.compute_key(ctx), "差分更新の鍵が不一致");
        for m2 in lp.position.legal_moves(ctx) {
            let u2 = lp.position.do_move(ctx, m2);
            assert_eq!(lp.position.key, lp.position.compute_key(ctx));
            lp.position.undo_move(m2, u2);
        }
        lp.position.undo_move(m, u);
        assert_eq!(lp.position, before, "取り消しで局面が復元されません");
    }
}

/// 小さな局面で、参照探索（5手以内）と df-pn の結論が矛盾しないことを確認する。
#[test]
fn dfpn_agrees_with_reference_on_small_positions() {
    let cases: Vec<(Vec<B>, Vec<(&str, i64)>)> = vec![
        (vec![(2, 1, "defender", "king", false), (3, 3, "attacker", "silver", false)], vec![("gold", 2)]),
        (vec![(1, 1, "defender", "king", false), (2, 1, "defender", "knight", false), (4, 2, "attacker", "bishop", false)], vec![("gold", 1)]),
        (vec![(5, 1, "defender", "king", false), (4, 4, "attacker", "lance", false)], vec![("gold", 1)]),
        (vec![(1, 2, "defender", "king", false), (3, 5, "attacker", "horse", false)], vec![]),
        (vec![(1, 1, "defender", "king", false), (1, 3, "attacker", "pawn", false), (3, 2, "attacker", "silver", false)], vec![("rook", 1)]),
        (vec![(5, 1, "defender", "king", false), (4, 1, "defender", "gold", false), (6, 1, "defender", "gold", false)], vec![("knight", 1), ("silver", 1)]),
        (vec![(9, 1, "defender", "king", false), (8, 1, "defender", "knight", false), (9, 3, "attacker", "pawn", false), (7, 3, "attacker", "knight", false)], vec![("gold", 1)]),
    ];
    for (board, hand) in cases {
        let board: Vec<B> = board
            .into_iter()
            .map(|b| if b.3 == "horse" { (b.0, b.1, b.2, "bishop", true) } else { b })
            .collect();
        let lp = load(&doc(&board, &hand, false, vec![], json!({})));
        let reference = reference::mate_length(&lp.ctx, &lp.position, 5);
        let r = solve(&lp.ctx, &lp.position, &limits());
        match reference {
            Some(n) => {
                assert_eq!(r.status, Status::Mate, "{board:?}");
                assert!(r.main_line.len() as u32 >= n, "参照探索より短い手順は不正");
                // 証明内の手順なので最短とは限らないが、手順は合法に再生できる
                let mut p = lp.position.clone();
                for &m in &r.main_line {
                    assert!(p.tsume_moves(&lp.ctx).contains(&m));
                    p.do_move(&lp.ctx, m);
                }
                assert!(p.tsume_moves(&lp.ctx).is_empty() && p.side_to_move == Side::Defender);
            }
            None => {
                // 5手以内に詰みがなければ、df-pn が詰みを返す場合は5手を超える手順のはず。
                if r.status == Status::Mate {
                    assert!(r.main_line.len() > 5, "{board:?}");
                }
            }
        }
    }
}

/// 乱数で作った小局面（標準駒・妃・砲）で、参照探索と df-pn の結論が矛盾しないことを確認する。
#[test]
fn random_positions_cross_check() {
    let mut seed: u64 = 0x1234_5678;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn", "custom.queen", "custom.cannon"];
    let hand_pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn", "custom.queen", "custom.cannon"];
    let (mut tried, mut mates, mut nomates, mut unknowns) = (0, 0, 0, 0);
    while tried < 60 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        let n_att = 1 + rnd(2);
        let n_def = rnd(2);
        for i in 0..(n_att + n_def) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            let side = if i < n_att { "attacker" } else { "defender" };
            board.push((f, r, side, pieces[rnd(pieces.len() as u64) as usize], false));
        }
        let mut hand = vec![(hand_pieces[rnd(hand_pieces.len() as u64) as usize], 1i64)];
        if rnd(2) == 0 {
            let h2 = hand_pieces[rnd(hand_pieces.len() as u64) as usize];
            if h2 != hand[0].0 {
                hand.push((h2, 1));
            }
        }
        let text = doc(&board, &hand, false, vec![queen(), cannon()],
            json!({"custom.queen": 2, "custom.cannon": 2}));
        let d = parse_document(&text).unwrap();
        let lp = match load_problem(&d.problem) {
            Ok(lp) => lp,
            Err(_) => continue, // 王手がかかっている・行き所なし等の不正配置は飛ばす
        };
        tried += 1;
        let reference = reference::mate_length(&lp.ctx, &lp.position, 3);
        let r = solve(&lp.ctx, &lp.position, &Limits { max_nodes: Some(300_000), ..Limits::default() });
        match &r.status {
            Status::Mate => mates += 1,
            Status::NoMate => nomates += 1,
            Status::Unknown(_) => unknowns += 1,
        }
        match reference {
            Some(n) => {
                assert_eq!(r.status, Status::Mate, "参照探索は{n}手詰：{board:?} {hand:?}");
                assert!(r.main_line.len() as u32 >= n);
            }
            None => {
                if r.status == Status::Mate {
                    assert!(r.main_line.len() > 3, "参照探索と矛盾：{board:?} {hand:?}");
                }
            }
        }
    }
    eprintln!("乱数局面 {tried}：詰み {mates}、不詰 {nomates}、未解決 {unknowns}");
    assert!(mates > 2, "詰みの例が少なすぎて検証になっていません");
}

/// 寿：入力図と記事掲載の参考手順611手が合法に再生でき、終局が詰みであること。
/// （手順の再生であり、寿を解いた合格判定ではない。仕様 15.3 段階2）
#[test]
fn kotobuki_reference_replays_to_mate() {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let root = env!("CARGO_MANIFEST_DIR");
            let text = std::fs::read_to_string(format!("{root}/../problems/kotobuki.json")).unwrap();
            let lp = load(&text);
            // 玉方の持ち駒は桂3（記事の「玉方の持駒は？」の答えと整合）
            let dh: Vec<(usize, u8)> = lp.position.hands[1].iter().copied().enumerate().filter(|(_, c)| *c > 0).collect();
            assert_eq!(dh, vec![(crate::piece::KNIGHT as usize, 3)]);
            let moves_text = std::fs::read_to_string(format!("{root}/../problems/kotobuki_reference_moves.txt")).unwrap();
            let body: String = moves_text.lines().skip_while(|l| l.trim() != "---").skip(1).collect::<Vec<_>>().join("\n");
            let line = crate::movetext::resolve_line(&lp.ctx, &lp.position, &body).unwrap();
            assert_eq!(line.len(), 611);
            let mut p = lp.position.clone();
            for &m in &line {
                p.do_move(&lp.ctx, m);
            }
            assert_eq!(p.side_to_move, Side::Defender);
            assert!(p.tsume_moves(&lp.ctx).is_empty(), "終局が詰みではありません");
        })
        .unwrap()
        .join()
        .unwrap();
}

/// 高速版の合法手生成が参照実装と一致すること（標準駒・妃・砲・独自駒、双玉を含む）。
#[test]
fn fast_movegen_matches_reference() {
    use crate::refgen::ref_tsume_moves;
    let mut seed: u64 = 0x9876_5432_1;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn",
        "custom.queen", "custom.cannon", "custom.step", "custom.promo_add", "custom.promo_replace"];
    let mut checked = 0;
    let mut positions = 0;
    while positions < 400 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(9) as u8;
        let ak = rnd(3) == 0;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        if ak {
            board.push((1 + rnd(9) as u8, 1 + rnd(9) as u8, "attacker", "king", false));
        }
        for _ in 0..(3 + rnd(8)) {
            let side = if rnd(2) == 0 { "attacker" } else { "defender" };
            let p = pieces[rnd(pieces.len() as u64) as usize];
            let prom = matches!(p, "rook" | "bishop" | "silver" | "pawn" | "custom.promo_add" | "custom.promo_replace") && rnd(3) == 0;
            board.push((1 + rnd(9) as u8, 1 + rnd(9) as u8, side, p, prom));
        }
        let mut seen = std::collections::HashSet::new();
        board.retain(|b| seen.insert((b.0, b.1)));
        let hand = vec![(pieces[rnd(7) as usize], 1 + rnd(2) as i64), ("custom.cannon", rnd(2) as i64)];
        let text = doc(&board, &hand, ak, vec![queen(), cannon(), forward_step(), promo_step("add"), promo_step("replace")],
            json!({"custom.queen": 2, "custom.cannon": 2, "custom.step": 2, "custom.promo_add": 2, "custom.promo_replace": 2}));
        let d = parse_document(&text).unwrap();
        let mut lp = match load_problem(&d.problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        positions += 1;
        let ctx = &lp.ctx;
        // ランダムに数手進めながら、各局面で両実装を比較する
        for _ in 0..8 {
            let mut a = lp.position.tsume_moves(ctx);
            let mut b = ref_tsume_moves(ctx, &mut lp.position);
            let key = |m: &Move| (m.from, m.to, m.kind, m.promote);
            a.sort_by_key(key);
            b.sort_by_key(key);
            assert_eq!(a, b, "合法手が参照実装と不一致：{board:?} 手番 {:?}", lp.position.side_to_move);
            assert_eq!(lp.position.key, lp.position.compute_key(ctx));
            checked += 1;
            if a.is_empty() {
                break;
            }
            let m = a[rnd(a.len() as u64) as usize];
            lp.position.do_move(ctx, m);
        }
    }
    eprintln!("比較した局面：{checked}");
}

/// 持ち駒の符号化と「全種類が以下か」の判定が、素朴な比較と一致すること。
#[test]
fn hand_codec_le_matches_naive() {
    use crate::solver::tt::HandCodec;
    let inv = [0u8, 2, 2, 4, 4, 4, 4, 18, 2, 1];
    let c = HandCodec::new(&inv).unwrap();
    let mut seed: u64 = 77;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..20000 {
        let a: Vec<u8> = inv.iter().map(|&n| rnd(n as u64 + 1) as u8).collect();
        let b: Vec<u8> = inv.iter().map(|&n| rnd(n as u64 + 1) as u8).collect();
        let (pa, pb) = (c.pack(&a), c.pack(&b));
        assert_eq!(c.unpack(pa), a);
        assert_eq!(c.le(pa, pb), a.iter().zip(&b).all(|(x, y)| x <= y), "{a:?} {b:?}");
    }
}

/// 寿を初形から（参考手順を与えずに）解き、証明木の検査まで通ること。
/// 実行に1分程度かかるため通常は省略。実行：cargo test --release kotobuki_solve -- --ignored
#[test]
#[ignore]
fn kotobuki_solve_from_initial_position() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024 * 1024)
        .spawn(|| {
            let root = env!("CARGO_MANIFEST_DIR");
            let text = std::fs::read_to_string(format!("{root}/../problems/kotobuki.json")).unwrap();
            let lp = load(&text);
            let r = solve(&lp.ctx, &lp.position, &Limits { max_memory_mib: Some(256), ..Limits::default() });
            assert_eq!(r.status, Status::Mate, "{:?}", r.status);
            assert!(r.proof_nodes > 0);
            eprintln!("寿：{} 手、探索 {} 局面、{:.1} 秒", r.main_line.len(), r.nodes, r.elapsed_seconds);
        })
        .unwrap()
        .join()
        .unwrap();
}

/// 一般駒の総枚数を減らす指定：玉方の持ち駒が減り、通常より多い指定はエラー。
#[test]
fn standard_inventory_reduction() {
    let base = doc(&[(5, 1, "defender", "king", false), (5, 3, "attacker", "pawn", false)], &[("gold", 1)], false, vec![], json!({}));
    let mut v: Value = serde_json::from_str(&base).unwrap();
    v["problem"]["standard_inventory"] = json!({"pawn": 10, "gold": 2});
    let lp = load(&v.to_string());
    let h = &lp.position.hands[Side::Defender.idx()];
    assert_eq!(h[crate::piece::PAWN as usize], 9); // 10 − 盤上1
    assert_eq!(h[crate::piece::GOLD as usize], 1); // 2 − 攻め方の持ち駒1
    v["problem"]["standard_inventory"] = json!({"pawn": 19});
    assert!(load_err(&v.to_string()).contains("範囲外"));
    v["problem"]["standard_inventory"] = json!({"king": 1});
    assert!(load_err(&v.to_string()).contains("一般駒"));
}

/// 前に1マス進む特殊駒。成りは type（add：後ろ1マスを追加、replace：横1マスだけになる）。
fn promo_step(kind: &str) -> Value {
    let extra = if kind == "add" { json!([[0, -1]]) } else { json!([[1, 0], [-1, 0]]) };
    json!({"id": format!("custom.promo_{kind}"), "name":"成る前進駒","symbol":"進","promotion_to":null,
      "captured_as": format!("custom.promo_{kind}"), "can_drop":true,
      "movement":[{"type":"leap","offsets":[[0,1]],"purpose":"both"}],
      "promotion":{"type":kind,"symbol":"昇","movement":[{"type":"leap","offsets":extra,"purpose":"both"}]}})
}

/// 特殊駒の成り（追加型・消失型）：成れる区域での成・不成、行き所のない場合の強制成り、成った後の動き。
#[test]
fn custom_piece_promotion() {
    for kind in ["add", "replace"] {
        let id = format!("custom.promo_{kind}");
        let mut lp = load(&doc(
            &[(9, 9, "defender", "king", false), (5, 4, "attacker", &id, false), (3, 2, "attacker", &id, false), (7, 2, "attacker", &id, true)],
            &[],
            false,
            vec![promo_step(kind)],
            json!({ id.clone(): 3 }),
        ));
        let k = crate::piece::STANDARD_KIND_COUNT as u8;
        let ms = lp.position.legal_moves(&lp.ctx);
        let has = |f1, r1, f2, r2, p| ms.contains(&Move { from: Some(make_sq(f1, r1)), to: make_sq(f2, r2), kind: k, promote: p });
        // 5四→5三：区域に入るので成・不成の両方
        assert!(has(5, 4, 5, 3, true) && has(5, 4, 5, 3, false), "{kind}");
        // 3二→3一：不成では行き所がないので成りのみ
        assert!(has(3, 2, 3, 1, true) && !has(3, 2, 3, 1, false), "{kind}");
        // 成った駒（7二）：追加型は前後、消失型は左右だけ
        if kind == "add" {
            assert!(has(7, 2, 7, 1, false) && has(7, 2, 7, 3, false) && !has(7, 2, 6, 2, false));
        } else {
            assert!(!has(7, 2, 7, 1, false) && !has(7, 2, 7, 3, false) && has(7, 2, 6, 2, false) && has(7, 2, 8, 2, false));
        }
        // 成った駒を取ると、成る前の駒として持ち駒になる
        assert_eq!(lp.ctx.kinds[k as usize].symbol_of(true), "昇");
    }
    // 不正な成りの定義はエラー
    let mut bad = promo_step("add");
    bad["promotion"]["type"] = json!("swap");
    assert!(load_err(&doc(&[(9, 9, "defender", "king", false)], &[], false, vec![bad], json!({"custom.promo_add": 1}))).contains("未対応"));
    let mut bad2 = promo_step("replace");
    bad2["promotion"]["movement"] = json!([]);
    assert!(load_err(&doc(&[(9, 9, "defender", "king", false)], &[], false, vec![bad2], json!({"custom.promo_replace": 1}))).contains("空"));
}

/// 回帰：玉1二・持駒 飛飛銀桂（利用者報告の21手詰）。証明の取り出しが経路依存の失敗記憶で
/// 途切れ「未解決」になっていた不具合の再発防止。release ビルドで約10秒。
#[test]
fn regress_hisha2_proof_extraction() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../problems/regress_01_hisha2.json")).unwrap();
        let lp = load(&text);
        let r = solve(&lp.ctx, &lp.position, &Limits { max_memory_mib: Some(256), ..Limits::default() });
        assert_eq!(r.status, Status::Mate, "{:?}", r.status);
        assert!(r.main_line.len() >= 21);
    }).unwrap().join().unwrap();
}

/// 回帰：報告問題の飛車1枚を砲にした問題（不詰）。循環に依存した不詰が確定した後、根拠に
/// なった子の暫定の記録が失われ、不詰の証拠を集められず「未解決」になっていた不具合の再発防止。
/// release ビルドで約20秒。
#[test]
fn regress_cannon_disproof_collection() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/regress_02_cannon.json")).unwrap();
        let lp = load(&text);
        let r = solve(&lp.ctx, &lp.position, &Limits { max_memory_mib: Some(256), ..Limits::default() });
        assert_eq!(r.status, Status::NoMate, "{:?}", r.status);
        assert!(r.proof_nodes > 0);
    }).unwrap().join().unwrap();
}

/// 手数の検証（無駄合い込み）の最短手数が、参照探索（全幅・反復深化）と一致すること。
/// 無駄合い除外の手数は、無駄合い込みの手数以下であること。
#[test]
fn length_search_matches_reference() {
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    let mut seed: u64 = 0x5151_2626;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let (mut tried, mut mates) = (0, 0);
    while tried < 120 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        for i in 0..(1 + rnd(3)) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" }, pieces[rnd(7) as usize], false));
        }
        let hand = vec![(pieces[rnd(7) as usize], 1i64), (pieces[rnd(7) as usize], 1i64)];
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for (k, c) in hand {
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += c; } else { hm.push((k, c)); }
        }
        let d = parse_document(&doc(&board, &hm, false, vec![], json!({}))).unwrap();
        let lp = match load_problem(&d.problem) { Ok(lp) => lp, Err(_) => continue };
        tried += 1;
        let refl = reference::mate_length(&lp.ctx, &lp.position, 5);
        let lim = LengthLimits { max_plies: 5, max_seconds: None, ..LengthLimits::default() };
        let inc = LengthSearch::new(&lp.ctx, MudaaiRule::Include, lim.clone()).run(&lp.position);
        assert_eq!(inc.plies, refl, "無駄合い込みの手数が参照探索と不一致：{board:?} {hm:?}");
        if let Some(n) = inc.plies {
            mates += 1;
            assert_eq!(inc.line.len() as u32, n, "手順の長さが手数と不一致");
            let exc = LengthSearch::new(&lp.ctx, MudaaiRule::Exclude, lim).run(&lp.position);
            assert!(exc.plies.map_or(false, |e| e <= n), "無駄合い除外の手数が無駄合い込みより長い：{board:?}");
        }
    }
    assert!(mates > 5, "詰みの例が少なすぎて検証になっていません（{mates}）");
}

/// 合成駒（飛車＋桂馬）。設定データだけで作る新しい駒の例（仕様 段階5）。
fn rook_knight() -> Value {
    json!({"id":"custom.rook_knight","name":"飛車桂","symbol":"騎","promotion_to":null,
      "captured_as":"custom.rook_knight","can_drop":true,"movement":[
        {"type":"ray","directions":[[0,1],[0,-1],[1,0],[-1,0]],"purpose":"both"},
        {"type":"leap","offsets":[[1,2],[-1,2]],"purpose":"both"}]})
}

/// 乱数の小局面（標準駒・妃・砲・合成駒）で、手数の検証（無駄合い込み）の手数が参照探索と一致し、
/// 並列版も同じ手数を返し、無駄合い除外の手数が無駄合い込み以下であること（仕様 段階5）。
/// 手数の検証の高速化（王手の候補の絞り込み、合駒の合法判定の省略、証明駒、二重カウント対策など）が
/// 特殊駒を含む局面でも結果を変えないことの確認。
#[test]
fn length_search_special_pieces_match_reference() {
    use crate::solver::length::{run_parallel, LengthLimits, LengthSearch, MudaaiRule};
    let mut seed: u64 = 0x7a7a_3131;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn",
        "custom.queen", "custom.cannon", "custom.rook_knight"];
    let (mut tried, mut mates, mut special_mates) = (0, 0, 0);
    while tried < 150 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        for i in 0..(1 + rnd(3)) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            let side = if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" };
            board.push((f, r, side, pieces[rnd(pieces.len() as u64) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..2 {
            let k = pieces[rnd(pieces.len() as u64) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += 1; } else { hm.push((k, 1)); }
        }
        let text = doc(&board, &hm, false, vec![queen(), cannon(), rook_knight()],
            json!({"custom.queen": 2, "custom.cannon": 2, "custom.rook_knight": 2}));
        let d = parse_document(&text).unwrap();
        let lp = match load_problem(&d.problem) { Ok(lp) => lp, Err(_) => continue };
        tried += 1;
        let refl = reference::mate_length(&lp.ctx, &lp.position, 5);
        let lim = LengthLimits { max_plies: 5, max_seconds: None, ..LengthLimits::default() };
        let inc = LengthSearch::new(&lp.ctx, MudaaiRule::Include, lim.clone()).run(&lp.position);
        assert_eq!(inc.plies, refl, "無駄合い込みの手数が参照探索と不一致：{board:?} {hm:?}");
        let par = run_parallel(&lp.ctx, MudaaiRule::Include, lim.clone(), &lp.position, 4, None);
        assert_eq!(par.plies, refl, "並列版の手数が参照探索と不一致：{board:?} {hm:?}");
        // 通常の解答（df-pn）も参照探索と矛盾しない
        let r = solve(&lp.ctx, &lp.position, &Limits { max_nodes: Some(300_000), ..Limits::default() });
        if let Some(n) = refl {
            mates += 1;
            if board.iter().any(|b| b.3.starts_with("custom.")) || hm.iter().any(|h| h.0.starts_with("custom.")) {
                special_mates += 1;
            }
            assert_eq!(inc.line.len() as u32, n, "手順の長さが手数と不一致");
            assert_eq!(r.status, Status::Mate, "df-pn が参照探索の{n}手詰を見つけない：{board:?} {hm:?}");
            let exc = LengthSearch::new(&lp.ctx, MudaaiRule::Exclude, lim).run(&lp.position);
            assert!(exc.plies.map_or(false, |e| e <= n), "無駄合い除外の手数が無駄合い込みより長い：{board:?}");
        } else if r.status == Status::Mate {
            assert!(r.main_line.len() > 5, "参照探索と矛盾：{board:?} {hm:?}");
        }
    }
    eprintln!("特殊駒入りの乱数局面 {tried}：詰み {mates}（うち特殊駒を含む {special_mates}）");
    assert!(special_mates > 5, "特殊駒を含む詰みの例が少なすぎて検証になっていません（{special_mates}）");
}

/// 特殊駒の定義を加えても（枚数0）、標準駒だけの局面の結果が変わらないこと（仕様 段階5）。
#[test]
fn custom_definitions_do_not_change_standard_results() {
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    let mut seed: u64 = 0x2468_ace0;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let mut tried = 0;
    while tried < 80 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        for i in 0..(1 + rnd(3)) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" }, pieces[rnd(7) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..2 {
            let k = pieces[rnd(7) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += 1; } else { hm.push((k, 1)); }
        }
        let plain = match load_problem(&parse_document(&doc(&board, &hm, false, vec![], json!({}))).unwrap().problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        let with = load_problem(&parse_document(&doc(&board, &hm, false, vec![queen(), cannon(), rook_knight()],
            json!({"custom.queen": 0, "custom.cannon": 0, "custom.rook_knight": 0}))).unwrap().problem)
            .expect("特殊駒の定義を加えると読み込めない");
        tried += 1;
        let lim = Limits { max_nodes: Some(300_000), ..Limits::default() };
        let (a, b) = (solve(&plain.ctx, &plain.position, &lim), solve(&with.ctx, &with.position, &lim));
        assert_eq!(a.status, b.status, "特殊駒の定義で詰み／不詰が変わった：{board:?} {hm:?}");
        assert_eq!(names(&plain, &a.main_line), names(&with, &b.main_line), "特殊駒の定義で手順が変わった：{board:?}");
        let ll = LengthLimits { max_plies: 7, max_seconds: None, ..LengthLimits::default() };
        for rule in [MudaaiRule::Include, MudaaiRule::Exclude] {
            let x = LengthSearch::new(&plain.ctx, rule, ll.clone()).run(&plain.position);
            let y = LengthSearch::new(&with.ctx, rule, ll.clone()).run(&with.position);
            assert_eq!(x.plies, y.plies, "特殊駒の定義で手数が変わった：{board:?} {hm:?} {rule:?}");
        }
    }
}

/// 作品検証（段階6）：乱数の小局面と乱数の基準手順で、余詰・最終手の別詰め・同手数の変化・
/// 基準より長い変化・基準より短い詰みの判定が、参照探索による総当たりの判定と一致すること（無駄合い込み）。
#[test]
fn work_verification_matches_brute_force() {
    work_verification_brute_force_cases(0x0b5e_55ed, false);
}

/// 作品検証の総当たりとの照合を、双玉の局面で行う（仕様 段階9 の総合検証：双玉）。
#[test]
fn work_verification_double_king_matches_brute_force() {
    work_verification_brute_force_cases(0x2d0b_5e55, true);
}

/// 作品検証の総当たりとの照合の本体。double_king なら攻め方の玉を玉方の玉の近くに置く。
fn work_verification_brute_force_cases(seed0: u64, double_king: bool) {
    use crate::solver::length::{LengthLimits, MudaaiRule};
    use crate::solver::work::{verify_work, FindingKind};
    use std::collections::BTreeSet;
    let mut seed: u64 = seed0;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n.max(1)
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let mut kinds_seen: BTreeSet<String> = BTreeSet::new();
    let mut leftover_multi = 0usize;
    let mut tried = 0;
    let mut attempts = 0;
    while tried < 60 && attempts < 5000 {
        attempts += 1;
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        if double_king {
            let af = (kf as i64 + rnd(7) as i64 - 3).clamp(1, 9) as u8;
            let ar = (kr as i64 + 2 + rnd(4) as i64).clamp(1, 9) as u8;
            board.push((af, ar, "attacker", "king", false));
        }
        for i in 0..(1 + rnd(3)) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" }, pieces[rnd(7) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..2 {
            let k = pieces[rnd(7) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += 1; } else { hm.push((k, 1)); }
        }
        let lp = match load_problem(&parse_document(&doc(&board, &hm, double_king, vec![], json!({}))).unwrap().problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        let ctx = &lp.ctx;
        if !reference::mates_within(ctx, &lp.position, 5) {
            continue;
        }
        // 乱数の基準手順：攻め方は「残りの予算以内に詰む王手」から、玉方は全ての応手から無作為に選ぶ
        let budget = 5;
        let mut pos = lp.position.clone();
        let mut line = Vec::new();
        let mut b = budget;
        loop {
            let ms = pos.tsume_moves(ctx);
            if ms.is_empty() {
                break;
            }
            let cands: Vec<Move> = if pos.side_to_move == Side::Attacker {
                ms.into_iter()
                    .filter(|&m| {
                        let mut c = pos.clone();
                        c.do_move(ctx, m);
                        reference::mates_within(ctx, &c, b - 1)
                    })
                    .collect()
            } else {
                ms
            };
            let m = cands[rnd(cands.len() as u64) as usize];
            pos.do_move(ctx, m);
            line.push(m);
            b -= 1;
        }
        let l = line.len() as u32;
        tried += 1;
        // 総当たりによる期待値：(手数位置, 指し手, 種類)
        let mut expect: BTreeSet<(usize, Option<(Option<u8>, u8, u8, bool)>, String)> = BTreeSet::new();
        let key = |m: Move| Some((m.from, m.to, m.kind, m.promote));
        if l >= 3 && reference::mates_within(ctx, &lp.position, l - 2) {
            expect.insert((0, None, "短い詰み".into()));
        }
        let mut p = lp.position.clone();
        for (i, &refm) in line.iter().enumerate() {
            let r = l - i as u32;
            if p.side_to_move == Side::Attacker {
                let mut c = p.clone();
                c.do_move(ctx, refm);
                if !reference::mates_within(ctx, &c, r - 1) {
                    expect.insert((i, key(refm), "基準の詰みなし".into()));
                }
            }
            for m in p.tsume_moves(ctx).into_iter().filter(|&m| m != refm) {
                let mut c = p.clone();
                c.do_move(ctx, m);
                // 個々の判定の独立した検査：総当たりの答えには一致、逆の答えには不一致を返す
                {
                    use crate::solver::lencheck::{QueryChecker, QueryOutcome};
                    let truth = reference::mates_within(ctx, &c, r - 1);
                    let mut qc = QueryChecker::new(ctx, MudaaiRule::Include, None, None);
                    assert_eq!(qc.confirm_mates(&c, r - 1, truth), QueryOutcome::Agree);
                    assert_eq!(qc.confirm_mates(&c, r - 1, !truth), QueryOutcome::Disagree);
                }
                if p.side_to_move == Side::Attacker {
                    if reference::mates_within(ctx, &c, r - 1) {
                        expect.insert((i, key(m), if r == 1 { "最終手の別詰め".into() } else { "余詰".into() }));
                    }
                } else if r >= 3 && reference::mates_within(ctx, &c, r - 3) {
                    // 短い変化：報告しない
                } else if reference::mates_within(ctx, &c, r - 1) {
                    expect.insert((i, key(m), "同手数".into()));
                } else {
                    expect.insert((i, key(m), "長い変化".into()));
                }
            }
            p.do_move(ctx, refm);
        }
        let rep = verify_work(ctx, &lp.position, &line, MudaaiRule::Include,
            LengthLimits { max_plies: 9, max_seconds: None, ..LengthLimits::default() });
        assert!(rep.completed(), "検査が完了しない：{board:?} {hm:?}");
        assert!(
            matches!(rep.check, Some((_, crate::solver::lencheck::CheckOutcome::Verified(_)))),
            "探索の判定が独立した検査を通らない：{board:?} {hm:?} {:?}", rep.check
        );
        assert!(rep.reference_ends_in_mate);
        let got: BTreeSet<(usize, Option<(Option<u8>, u8, u8, bool)>, String)> = rep
            .findings
            .iter()
            .map(|f| {
                let k = match f.kind {
                    FindingKind::ShorterMate => "短い詰み",
                    FindingKind::AltMate => "余詰",
                    FindingKind::AltFinalMate => "最終手の別詰め",
                    FindingKind::SameLengthNoLeftover | FindingKind::SameLengthLeftover | FindingKind::SameLengthMixed => "同手数",
                    FindingKind::LongerVariation => "長い変化",
                    FindingKind::ReferenceNotMate => "基準の詰みなし",
                };
                (f.ply, f.mv.and_then(key), k.to_string())
            })
            .collect();
        assert_eq!(got, expect, "作品検証の判定が総当たりと不一致：{board:?} {hm:?} 基準 {:?}", names(&lp, &line));
        // 同手数の変化の手順は、分岐局面から数えて基準と同じ手数で詰む
        for f in &rep.findings {
            kinds_seen.insert(f.kind.describe().to_string());
            if matches!(f.kind, FindingKind::SameLengthNoLeftover | FindingKind::SameLengthLeftover) {
                assert_eq!(f.line.len() as u32, l - f.ply as u32, "同手数の変化の手順の長さ");
            }
        }
        // 最短手数での全ての最善・最長手順の駒余りが、総当たりの列挙と一致する
        if let (Some(t), Some(lo)) = (rep.shortest, &rep.shortest_leftovers) {
            assert!(lo.complete);
            let got: BTreeSet<Vec<u8>> = lo.patterns.iter().map(|p| p.hand.clone()).collect();
            let want = brute_leftovers(ctx, &lp.position, t);
            assert_eq!(got, want, "駒余りの列挙が総当たりと不一致：{board:?} {hm:?}");
            for pt in &lo.patterns {
                // 例の手順は最短手数の長さで、その駒余りになる
                assert_eq!(pt.line.len() as u32, t, "例の手順の長さ");
                let mut q = lp.position.clone();
                for &m in &pt.line {
                    q.do_move(ctx, m);
                }
                assert_eq!(q.hands[Side::Attacker.idx()], pt.hand);
            }
            leftover_multi += usize::from(got.len() > 1);
        }
        // 同手数の変化の分類（全手順の駒余り）も総当たりと一致する
        for f in &rep.findings {
            if let Some(lo) = &f.leftovers {
                let mut q = lp.position.clone();
                for &m in &line[..f.ply] {
                    q.do_move(ctx, m);
                }
                q.do_move(ctx, f.mv.unwrap());
                let want = brute_leftovers(ctx, &q, l - f.ply as u32 - 1);
                let got: BTreeSet<Vec<u8>> = lo.patterns.iter().map(|p| p.hand.clone()).collect();
                assert_eq!(got, want, "同手数の変化の駒余りが総当たりと不一致：{board:?} {hm:?}");
                let none_left = want.iter().any(|h| h.iter().all(|&c| c == 0));
                let some_left = want.iter().any(|h| h.iter().any(|&c| c > 0));
                let k = match (none_left, some_left) {
                    (true, true) => FindingKind::SameLengthMixed,
                    (true, false) => FindingKind::SameLengthNoLeftover,
                    _ => FindingKind::SameLengthLeftover,
                };
                assert_eq!(f.kind, k, "同手数の変化の分類");
            }
        }
        // 根の最短手数も参照探索と一致する（9手以内）
        let refs = reference::mate_length(ctx, &lp.position, 9);
        assert_eq!(rep.shortest, refs, "根の最短手数が参照探索と不一致：{board:?} {hm:?}");
    }
    eprintln!("作品検証の照合（双玉 {double_king}）{tried} 問、見つかった種類：{kinds_seen:?}、駒余りが複数ある問題 {leftover_multi}");
    assert!(tried >= 30, "検証した問題が少なすぎます（{tried}）");
    for k in ["余詰", "最終手の別詰め", "基準より長く逃れる応手"] {
        assert!(kinds_seen.contains(k), "{k} の例がなく検証になっていません：{kinds_seen:?}");
    }
}

/// 作品検証：上限で打ち切られた検査は完了と表示しない（仕様 第11節、段階6の合格条件）。
#[test]
fn work_verification_abort_is_not_complete() {
    use crate::solver::length::{LengthLimits, MudaaiRule};
    use crate::solver::work::verify_work;
    // 玉1二・持駒 飛飛銀桂（報告問題）の作意の主手順の初めの3手を基準手順にし、局面数の上限を小さくする
    let lp = load(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../problems/regress_01_hisha2.json")).unwrap());
    let ctx = &lp.ctx;
    let mut pos = lp.position.clone();
    let mut line = Vec::new();
    for (f, r, from) in [(1u8, 4u8, None), (2, 1, Some((1u8, 2u8))), (1, 1, None)] {
        let m = pos.tsume_moves(ctx).into_iter().find(|m| m.to == make_sq(f, r) && m.from == from.map(|(a, b)| make_sq(a, b))
            && (from.is_some() || ctx.kinds[m.kind as usize].id == "rook")).expect("手が見つからない");
        pos.do_move(ctx, m);
        line.push(m);
    }
    let rep = verify_work(ctx, &lp.position, &line, MudaaiRule::Exclude,
        LengthLimits { max_nodes: 2000, max_seconds: None, ..LengthLimits::default() });
    assert!(!rep.completed(), "打ち切られた検査が完了と表示される");
    assert!(rep.abort_reason.is_some());
    assert!(rep.shortest.is_none(), "打ち切られたのに最短手数を確定している");
}

/// 標準駒だけの乱数局面で、高速な合法手生成（指さずに王手・玉の移動を判定する標準駒専用の処理を含む）が
/// 参照実装と一致すること。攻め方の玉あり・なしの両方を含む。
#[test]
fn fast_movegen_standard_only_matches_reference() {
    use crate::refgen::ref_tsume_moves;
    let mut seed: u64 = 0x3141_5926_5;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let (mut checked, mut positions, mut nonempty) = (0, 0, 0);
    while positions < 600 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(9) as u8;
        let ak = rnd(4) == 0;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        if ak {
            board.push((1 + rnd(9) as u8, 1 + rnd(9) as u8, "attacker", "king", false));
        }
        for _ in 0..(3 + rnd(10)) {
            let side = if rnd(2) == 0 { "attacker" } else { "defender" };
            let p = pieces[rnd(7) as usize];
            let prom = matches!(p, "rook" | "bishop" | "silver" | "pawn" | "knight" | "lance") && rnd(3) == 0;
            // 玉の近くの直線上に駒を置きやすくする（開き王手・ピンの例を増やす）
            let (f, r) = if rnd(2) == 0 {
                let d = 1 + rnd(4) as i64;
                let (df, dr) = [(0, 1), (0, -1), (1, 0), (-1, 0), (1, 1), (-1, 1), (1, -1), (-1, -1)][rnd(8) as usize];
                ((kf as i64 + df * d).clamp(1, 9) as u8, (kr as i64 + dr * d).clamp(1, 9) as u8)
            } else {
                (1 + rnd(9) as u8, 1 + rnd(9) as u8)
            };
            board.push((f, r, side, p, prom));
        }
        let mut seen = std::collections::HashSet::new();
        board.retain(|b| seen.insert((b.0, b.1)));
        let hand = vec![(pieces[rnd(7) as usize], 1 + rnd(2) as i64)];
        let text = doc(&board, &hand, ak, vec![], json!({}));
        let d = parse_document(&text).unwrap();
        let mut lp = match load_problem(&d.problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        positions += 1;
        let ctx = &lp.ctx;
        for _ in 0..10 {
            let mut a = lp.position.tsume_moves(ctx);
            let mut b = ref_tsume_moves(ctx, &mut lp.position);
            let key = |m: &Move| (m.from, m.to, m.kind, m.promote);
            a.sort_by_key(key);
            b.sort_by_key(key);
            assert_eq!(a, b, "合法手が参照実装と不一致：{board:?} 手番 {:?}", lp.position.side_to_move);
            checked += 1;
            if a.is_empty() {
                break;
            }
            nonempty += 1;
            let m = a[rnd(a.len() as u64) as usize];
            lp.position.do_move(ctx, m);
        }
    }
    eprintln!("標準駒だけで比較した局面：{checked}（手のある局面 {nonempty}）");
    assert!(nonempty > 500);
}

/// 総当たり：局面 pos（最短手数 rest、無駄合い込み）から攻め方最短・玉方最長の全手順をたどった終局の持ち駒の集合。
fn brute_leftovers(ctx: &Ctx, pos: &Position, rest: u32) -> std::collections::BTreeSet<Vec<u8>> {
    let mut out = std::collections::BTreeSet::new();
    let mut p = pos.clone();
    let moves = p.tsume_moves(ctx);
    if p.side_to_move == Side::Defender {
        if moves.is_empty() {
            out.insert(p.hands[Side::Attacker.idx()].clone());
            return out;
        }
        for m in moves {
            let mut c = p.clone();
            c.do_move(ctx, m);
            if rest >= 3 && reference::mates_within(ctx, &c, rest - 3) {
                continue;
            }
            out.extend(brute_leftovers(ctx, &c, rest - 1));
        }
    } else {
        for m in moves {
            let mut c = p.clone();
            c.do_move(ctx, m);
            if reference::mates_within(ctx, &c, rest - 1) {
                out.extend(brute_leftovers(ctx, &c, rest - 1));
            }
        }
    }
    out
}

/// 手数の検証の独立した検査（lencheck）：乱数の局面で確定した手数が検査を通り、
/// わざと誤った手数（±2）を渡すと不一致になること。標準駒と特殊駒、無駄合い込み・除外の両方。
#[test]
fn length_check_independent() {
    use crate::solver::lencheck::{check_length, CheckOutcome};
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    let mut seed: u64 = 0x1e9c_4ec4;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn", "custom.queen", "custom.cannon"];
    let (mut tried, mut verified, mut wrong) = (0, 0, 0);
    while tried < 120 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        for i in 0..(1 + rnd(3)) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" }, pieces[rnd(pieces.len() as u64) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..2 {
            let k = pieces[rnd(pieces.len() as u64) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += 1; } else { hm.push((k, 1)); }
        }
        let text = doc(&board, &hm, false, vec![queen(), cannon()], json!({"custom.queen": 2, "custom.cannon": 2}));
        let lp = match load_problem(&parse_document(&text).unwrap().problem) { Ok(lp) => lp, Err(_) => continue };
        tried += 1;
        for rule in [MudaaiRule::Include, MudaaiRule::Exclude] {
            let lim = LengthLimits { max_plies: 7, max_seconds: None, ..LengthLimits::default() };
            let r = LengthSearch::new(&lp.ctx, rule, lim).run(&lp.position);
            let t = match r.plies { Some(t) => t, None => continue };
            match &r.check {
                Some(CheckOutcome::Verified(_)) => verified += 1,
                other => panic!("確定した手数が検査を通らない：{other:?} {board:?} {hm:?} {rule:?}"),
            }
            // 誤った手数
            for bad in [t + 2, t.saturating_sub(2)] {
                if bad == t || bad == 0 {
                    continue;
                }
                let c = check_length(&lp.ctx, &lp.position, rule, bad, None, u64::MAX, None, None);
                assert!(matches!(c, CheckOutcome::Failed(_)), "誤った手数 {bad}（正しくは {t}）が検査を通った：{board:?} {hm:?} {rule:?}");
                wrong += 1;
            }
        }
    }
    eprintln!("独立した検査：検査済み {verified}、誤った手数の検出 {wrong}");
    assert!(verified > 20 && wrong > 20);
}

/// 双玉（攻め方にも玉がある）の乱数局面で、参照探索（全幅・反復深化）と df-pn・手数の検証・
/// 独立した検査の結論が一致すること（仕様 段階9 の総合検証：双玉）。攻め方の玉は玉方の玉の近くに置き、
/// 逆王手（玉方の王手をかけ返す応手）や自玉への王手を避ける制約が起きやすくする。
#[test]
fn double_king_search_matches_reference() {
    use crate::solver::lencheck::CheckOutcome;
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    let mut seed: u64 = 0x2d0b_1e4b;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let (mut tried, mut mates, mut counter_checks) = (0, 0, 0);
    while tried < 150 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        let af = (kf as i64 + rnd(7) as i64 - 3).clamp(1, 9) as u8;
        let ar = (kr as i64 + 2 + rnd(4) as i64).clamp(1, 9) as u8;
        board.push((af, ar, "attacker", "king", false));
        for i in 0..(2 + rnd(3)) {
            let f = (kf as i64 + rnd(7) as i64 - 3).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(6) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" }, pieces[rnd(7) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..(1 + rnd(2)) {
            let k = pieces[rnd(7) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += 1; } else { hm.push((k, 1)); }
        }
        let lp = match load_problem(&parse_document(&doc(&board, &hm, true, vec![], json!({}))).unwrap().problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        tried += 1;
        let ctx = &lp.ctx;
        // 玉方の応手に逆王手があるかを数える（検証の対象になっていることの確認用）
        let mut p = lp.position.clone();
        for m in p.tsume_moves(ctx) {
            let u = p.do_move(ctx, m);
            if p.tsume_moves(ctx).iter().any(|&d| {
                let u2 = p.do_move(ctx, d);
                let c = p.in_check(ctx, Side::Attacker);
                p.undo_move(d, u2);
                c
            }) {
                counter_checks += 1;
            }
            p.undo_move(m, u);
        }
        let refl = reference::mate_length(ctx, &lp.position, 5);
        // df-pn（無駄合い込み）：参照探索と矛盾しない
        let r = solve(ctx, &lp.position, &Limits { max_nodes: Some(300_000), ..Limits::default() });
        match refl {
            Some(n) => {
                assert_eq!(r.status, Status::Mate, "参照探索は{n}手詰：{board:?} {hm:?}");
                assert!(r.main_line.len() as u32 >= n);
                let mut q = lp.position.clone();
                for &m in &r.main_line {
                    assert!(q.tsume_moves(ctx).contains(&m), "手順が合法でない：{board:?} {hm:?}");
                    q.do_move(ctx, m);
                }
                assert!(q.side_to_move == Side::Defender && q.tsume_moves(ctx).is_empty(), "手順の終局が詰みでない");
            }
            None => {
                if r.status == Status::Mate {
                    assert!(r.main_line.len() > 5, "参照探索と矛盾：{board:?} {hm:?}");
                }
            }
        }
        // 手数の検証：無駄合い込みは参照探索と一致し、確定した手数は独立した検査を通る
        let lim = LengthLimits { max_plies: 5, max_seconds: None, ..LengthLimits::default() };
        let inc = LengthSearch::new(ctx, MudaaiRule::Include, lim.clone()).run(&lp.position);
        assert_eq!(inc.plies, refl, "無駄合い込みの手数が参照探索と不一致：{board:?} {hm:?}");
        if let Some(n) = inc.plies {
            mates += 1;
            assert!(matches!(inc.check, Some(CheckOutcome::Verified(_))), "検査を通らない：{:?} {board:?} {hm:?}", inc.check);
            let exc = LengthSearch::new(ctx, MudaaiRule::Exclude, lim).run(&lp.position);
            let e = exc.plies.expect("無駄合い込みで詰むなら除外でも詰む");
            assert!(e <= n, "無駄合い除外の手数が無駄合い込みより長い：{board:?} {hm:?}");
            assert!(matches!(exc.check, Some(CheckOutcome::Verified(_))), "検査を通らない（除外）：{:?} {board:?} {hm:?}", exc.check);
        }
    }
    eprintln!("双玉の乱数局面 {tried}：詰み {mates}、逆王手のある王手 {counter_checks}");
    assert!(mates > 10 && counter_checks > 10, "検証の対象が少なすぎます（詰み {mates}、逆王手 {counter_checks}）");
}

/// 低メモリ（記録の整理が頻繁に起きる）でも、結果は正しいか「未確認／未解決」のどちらかで、
/// 誤った結論を出さないこと（仕様 段階9 の総合検証：低メモリ）。手数の検証（7手まで。残り5手以下は記録を
/// 作らないため）と df-pn を 1MiB の上限で動かし、参照探索と突き合わせる。
#[test]
fn low_memory_results_are_correct_or_unknown() {
    use crate::solver::lencheck::CheckOutcome;
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    let mut seed: u64 = 0x10a3_e3e7;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let (mut tried, mut decided, mut unknown) = (0, 0, 0);
    while tried < 120 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        for i in 0..(1 + rnd(3)) {
            let f = (kf as i64 + rnd(5) as i64 - 2).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(4) as i64).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(2) == 0 { "attacker" } else { "defender" }, pieces[rnd(7) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..(2 + rnd(2)) {
            let k = pieces[rnd(7) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) { e.1 += 1; } else { hm.push((k, 1)); }
        }
        let lp = match load_problem(&parse_document(&doc(&board, &hm, false, vec![], json!({}))).unwrap().problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        tried += 1;
        let ctx = &lp.ctx;
        let refl = reference::mate_length(ctx, &lp.position, 7);
        for rule in [MudaaiRule::Include, MudaaiRule::Exclude] {
            let lim = LengthLimits { max_plies: 7, max_seconds: None, max_memory_mib: 1, ..LengthLimits::default() };
            let r = LengthSearch::new(ctx, rule, lim).run(&lp.position);
            match r.plies {
                Some(n) => {
                    decided += 1;
                    if rule == MudaaiRule::Include {
                        assert_eq!(Some(n), refl, "低メモリで手数が参照探索と不一致：{board:?} {hm:?}");
                    } else {
                        // 無駄合いを除くと短くなり得る（込みで7手以内に詰まなくても除外では詰むことがある）
                        assert!(refl.map_or(true, |m| n <= m), "低メモリで除外の手数が込みより長い：{board:?} {hm:?}");
                    }
                    assert!(matches!(r.check, Some(CheckOutcome::Verified(_))), "低メモリで検査を通らない：{:?}", r.check);
                }
                None => {
                    // 7手以内に詰まない（参照探索と一致）か、メモリ上限による未確認
                    let mem = r.reason.as_deref().map_or(false, |s| s.contains("メモリ"));
                    if mem {
                        unknown += 1;
                    } else if rule == MudaaiRule::Include {
                        assert_eq!(refl, None, "低メモリで詰みを見落とした：{board:?} {hm:?} {:?}", r.reason);
                    }
                }
            }
        }
        let r = solve(ctx, &lp.position, &Limits { max_nodes: Some(300_000), max_memory_mib: Some(1), ..Limits::default() });
        match (&r.status, refl) {
            (Status::NoMate, Some(n)) => panic!("低メモリで不詰と誤判定（参照探索は{n}手詰）：{board:?} {hm:?}"),
            (Status::Mate, None) => assert!(r.main_line.len() > 7, "低メモリで参照探索と矛盾：{board:?} {hm:?}"),
            _ => {}
        }
    }
    eprintln!("低メモリの乱数局面 {tried}：確定 {decided}、メモリ上限で未確認 {unknown}");
    assert!(decided > 20);
}

/// 調査用：品質優先の手順（ReturnMode=Quality）を、乱数局面で Verified の手順と比べる。
/// cargo test --release -- --ignored quality_vs_verified --nocapture
/// 表示：一致／同じ手数で違う手順／短い（玉方が最善でない）／長い（攻め方が最短でない）の数と時間。
/// 環境変数 TSUME_QEVAL_N（局面数、既定300）、TSUME_QEVAL_SEED（乱数の種）。
#[test]
#[ignore]
fn quality_vs_verified() {
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    let n_target: usize = std::env::var("TSUME_QEVAL_N").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
    let mut seed: u64 = std::env::var("TSUME_QEVAL_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(0x9E37_79B9);
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let pieces = ["rook", "bishop", "gold", "silver", "knight", "lance", "pawn"];
    let (mut same, mut same_len, mut shorter, mut longer, mut qfail) = (0, 0, 0, 0, 0);
    let mut beyond_mudaai = 0;
    let (mut t_ver, mut t_q, mut t_first) = (0.0f64, 0.0f64, 0.0f64);
    let mut first_same = 0;
    let mut tried = 0;
    let mut examples: Vec<String> = Vec::new();
    let mut total = 0;
    while total < n_target && tried < n_target * 200 {
        tried += 1;
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(3) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        for i in 0..(2 + rnd(4)) {
            let f = (kf as i64 + rnd(7) as i64 - 3).clamp(1, 9) as u8;
            let r = (kr as i64 + rnd(5) as i64 - 1).clamp(1, 9) as u8;
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            board.push((f, r, if i == 0 || rnd(3) != 0 { "attacker" } else { "defender" }, pieces[rnd(7) as usize], false));
        }
        let mut hm: Vec<(&str, i64)> = Vec::new();
        for _ in 0..(1 + rnd(3)) {
            let k = pieces[rnd(7) as usize];
            if let Some(e) = hm.iter_mut().find(|e| e.0 == k) {
                e.1 += 1;
            } else {
                hm.push((k, 1));
            }
        }
        let text = doc(&board, &hm, false, vec![], json!({}));
        let d = match parse_document(&text) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let lp = match load_problem(&d.problem) {
            Ok(lp) => lp,
            Err(_) => continue,
        };
        if lp.position.side_to_move != Side::Attacker || lp.position.clone().tsume_moves(&lp.ctx).is_empty() {
            continue;
        }
        let lim = LengthLimits { max_plies: 15, max_seconds: Some(20.0), ..LengthLimits::default() };
        let v = LengthSearch::new(&lp.ctx, MudaaiRule::Exclude, lim.clone()).run(&lp.position);
        let Some(vn) = v.plies else { continue };
        if vn < 5 {
            continue; // 短すぎる問題は玉方の選択がほとんどないので数えない
        }
        total += 1;
        t_ver += v.elapsed_seconds;
        let mut ls = LengthSearch::new(&lp.ctx, MudaaiRule::Exclude, lim);
        let q = ls.quality(&lp.position);
        t_q += q.elapsed_seconds;
        if let Some((fd, ft)) = q.first {
            t_first += ft;
            if fd == vn {
                first_same += 1;
            }
        }
        let name = |l: &[Move]| line_names(&lp.ctx, &lp.position, l).join(" ");
        match q.plies {
            None => qfail += 1,
            Some(_) if q.line == v.line => same += 1,
            // Verified は「以下無駄合い」で手順を終え、Quality はその先も無駄合いでない応手で詰みまで指した
            Some(_) if v.ends_with_mudaai && q.line.len() > v.line.len() && q.line[..v.line.len()] == v.line[..] => beyond_mudaai += 1,
            Some(_) => {
                let ql = q.line.len() as u32;
                if ql == vn {
                    same_len += 1;
                } else if ql < vn {
                    shorter += 1;
                } else {
                    longer += 1;
                }
                // TSUME_QEVAL_DUMP=フォルダ：食い違った局面を問題ファイルとして書き出す（1件ずつ調べる用）
                if let Ok(dir) = std::env::var("TSUME_QEVAL_DUMP") {
                    let tag = if ql == vn { "same" } else if ql < vn { "short" } else { "long" };
                    let _ = std::fs::write(format!("{dir}/{total:03}_{tag}_{vn}.json"), &text);
                }
                if examples.len() < 12 {
                    examples.push(format!("{board:?} {hm:?}\n  Verified {vn}手：{}\n  Quality  {ql}手：{}", name(&v.line), name(&q.line)));
                }
            }
        }
    }
    for e in &examples {
        eprintln!("{e}");
    }
    eprintln!(
        "品質の比較 {total}局面（5手以上、乱数 {tried}）：一致 {same}、以下無駄合いの先まで続けた {beyond_mudaai}、同じ手数で別の手順 {same_len}、短い {shorter}、長い {longer}、失敗 {qfail}"
    );
    eprintln!("  最初の詰みの手数が最短と同じ {first_same}");
    eprintln!("  時間の合計：Verified {t_ver:.2} 秒、Quality {t_q:.2} 秒（うち最初の詰みまで {t_first:.2} 秒）");
}

/// 合法手の判定の前計算（王手の駒・ピン、Position::pin_info）が、指して確かめる従来の方法と一致する。
/// 乱数局面で、攻め方の全ての王手の後の玉方の合法手を両方の方法で求めて比べる。ピンされた駒が現れるよう、
/// 玉の近くに双方の駒、離れた所に飛・角・香を置く。
#[test]
fn pin_info_legal_moves_match_slow() {
    let mut seed: u64 = 0xABCD_1234;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let near = ["gold", "silver", "knight", "pawn", "lance", "bishop", "rook"];
    let far = ["rook", "bishop", "lance"];
    let (mut checked, mut pinned_seen, mut kfree_checked) = (0usize, 0usize, 0usize);
    for _ in 0..400 {
        let kf = 1 + rnd(9) as u8;
        let kr = 1 + rnd(5) as u8;
        let mut board: Vec<B> = vec![(kf, kr, "defender", "king", false)];
        // ピンの形：玉の隣（向き d）に玉方の駒、同じ直線の先に攻め方の飛・角（縦は香も）
        let dirs: [(i64, i64); 8] = [(0, 1), (0, -1), (1, 0), (-1, 0), (1, 1), (1, -1), (-1, 1), (-1, -1)];
        let (df, dr) = dirs[rnd(8) as usize];
        let dist = 2 + rnd(4) as i64;
        let (pf, pr) = (kf as i64 + df, kr as i64 + dr);
        let (af, ar) = (kf as i64 + df * dist, kr as i64 + dr * dist);
        if (1..=9).contains(&pf) && (1..=9).contains(&pr) && (1..=9).contains(&af) && (1..=9).contains(&ar) {
            let pinner = if df != 0 && dr != 0 { "bishop" } else if df == 0 && dr > 0 && rnd(2) == 0 { "lance" } else { "rook" };
            board.push((pf as u8, pr as u8, "defender", near[rnd(near.len() as u64) as usize], false));
            board.push((af as u8, ar as u8, "attacker", pinner, rnd(3) == 0));
        }
        for i in 0..(2 + rnd(4)) {
            let (f, r, kinds): (u8, u8, &[&str]) = if i % 2 == 0 {
                ((kf as i64 + rnd(3) as i64 - 1).clamp(1, 9) as u8, (kr as i64 + rnd(3) as i64 - 1).clamp(1, 9) as u8, &near)
            } else {
                (1 + rnd(9) as u8, 1 + rnd(9) as u8, &far)
            };
            if board.iter().any(|b| (b.0, b.1) == (f, r)) {
                continue;
            }
            let side = if rnd(2) == 0 { "attacker" } else { "defender" };
            board.push((f, r, side, kinds[rnd(kinds.len() as u64) as usize], rnd(4) == 0 && i % 2 == 1));
        }
        let hand = vec![("gold", 1i64), ("pawn", 1i64)];
        let Ok(d) = parse_document(&doc(&board, &hand, false, vec![], json!({}))) else { continue };
        let Ok(mut lp) = load_problem(&d.problem) else { continue };
        let ctx = &lp.ctx;
        let pos = &mut lp.position;
        if pos.in_check(ctx, Side::Defender) {
            continue;
        }
        for m in pos.tsume_moves(ctx) {
            let u = pos.do_move(ctx, m);
            let mut fast = pos.legal_moves(ctx);
            let mut slow = pos.legal_moves_slow(ctx);
            fast.sort_by_key(|x| (x.from, x.to, x.kind, x.promote));
            slow.sort_by_key(|x| (x.from, x.to, x.kind, x.promote));
            assert_eq!(fast, slow, "合法手が不一致：{board:?} 王手 {m:?}");
            // 玉の逃げ道の数：利きを重ねた集合で求める方法と、周りのマスごとに調べる方法が一致する
            if let Some(k) = (0..81u8).find(|&sq| matches!(pos.board[sq as usize], Some(p) if p.side == Side::Defender && ctx.kinds[p.kind as usize].is_king)) {
                kfree_checked += 1;
                assert_eq!(pos.king_free_squares(ctx, Side::Defender), pos.king_free_squares_slow(ctx, Side::Defender, k), "逃げ道の数が不一致：{board:?} 王手 {m:?}");
            }
            if pos.pin_info(ctx, Side::Defender).map_or(false, |p| p.pinned != 0) {
                pinned_seen += 1;
            }
            checked += 1;
            pos.undo_move(m, u);
        }
    }
    eprintln!("ピンの判定の照合：{checked} 局面（ピンされた駒あり {pinned_seen}、逃げ道の数の照合 {kfree_checked}）");
    assert_eq!(kfree_checked, checked, "逃げ道の数の照合が行われていません");
    assert!(checked > 500 && pinned_seen > 50, "照合の局面が少なすぎます（{checked}、ピン {pinned_seen}）");
}

/// 無駄合いの基準 v3（ExcludeAny）：遠くの王手への合駒を別の駒で取る形を無駄合いとする。
/// 利用者の実験の35手詰（攻め方 玉9一・持駒 飛角金2、玉方 玉2一）の26手目の後の局面で、
/// v2 は途中の △2六桂打 を有効な合駒として残り11手、v3 は無駄合いとして残り9手（SeoTsume と同じ数え方）。
/// どちらも独立した検査を通る。
#[test]
fn mudaai_v3_counts_far_interpose_captured_by_other_piece_as_useless() {
    use crate::sfen::{problem_from_position, DefenderHand};
    use crate::solver::length::{LengthLimits, LengthSearch, MudaaiRule};
    use crate::solver::lencheck::CheckOutcome;
    let args: Vec<&str> = "sfen K6k1/9/9/9/9/9/9/9/9 b RB2Grb2g4s4n4l18p 1 moves R*2c B*2b G*3b 2a3b B*4a 3b4a 2c4c+ P*4b G*5b 4a3a 5b4b 3a2a 4b3b 2a1b 3b2b 1b2b B*4d 2b1b 4c3b 1b1c 3b2b 1c1d P*1e 1d1e 4d3c+ 1e1f"
        .split_whitespace()
        .collect();
    let sp = problem_from_position(&args, DefenderHand::FromSfen, "exclude").unwrap();
    let lp = load_problem(&sp.problem).unwrap();
    for (rule, expect) in [(MudaaiRule::Exclude, 11), (MudaaiRule::ExcludeAny, 9)] {
        let lim = LengthLimits { max_plies: 15, max_seconds: Some(60.0), ..LengthLimits::default() };
        let r = LengthSearch::new(&lp.ctx, rule, lim).run(&lp.position);
        assert_eq!(r.plies, Some(expect), "{rule:?} の手数");
        assert!(matches!(r.check, Some(CheckOutcome::Verified(_))), "{rule:?} の独立した検査：{:?}", r.check.as_ref().map(|c| c.describe()));
    }
}
