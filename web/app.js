// 詰将棋AI 画面の処理。
// 問題データは tsume-project 形式（engine/src/problem.rs と同じ）で保持し、
// 入力検査と探索は Web Worker 内の WebAssembly エンジンに任せる。
'use strict';

const RANK_KANJI = ['一', '二', '三', '四', '五', '六', '七', '八', '九'];
// エンジンから駒情報を受け取る前の既定値（標準駒）
const STANDARD_KINDS = [
  { id: 'king', name: '玉将', symbol: '玉', promoted_symbol: null, can_promote: false },
  { id: 'rook', name: '飛車', symbol: '飛', promoted_symbol: '龍', can_promote: true },
  { id: 'bishop', name: '角行', symbol: '角', promoted_symbol: '馬', can_promote: true },
  { id: 'gold', name: '金将', symbol: '金', promoted_symbol: null, can_promote: false },
  { id: 'silver', name: '銀将', symbol: '銀', promoted_symbol: '全', can_promote: true },
  { id: 'knight', name: '桂馬', symbol: '桂', promoted_symbol: '圭', can_promote: true },
  { id: 'lance', name: '香車', symbol: '香', promoted_symbol: '杏', can_promote: true },
  { id: 'pawn', name: '歩兵', symbol: '歩', promoted_symbol: 'と', can_promote: true },
];
const STANDARD_INVENTORY = { rook: 2, bishop: 2, gold: 4, silver: 4, knight: 4, lance: 4, pawn: 18 };
const DEFAULT_RULES = {
  id: 'standard-tsume-with-custom-pieces', version: 1, board_size: [9, 9], turn: 'attacker',
  attacker_king: false, continuous_check: true, pawn_drop_mate: 'forbidden',
  dead_end_move_or_drop: 'forbidden', repetition: 'not_mate', mudaai: 'exclude',
  defender_hand: 'remaining_inventory',
};

const $ = (id) => document.getElementById(id);
// 更新したファイルが確実に読み込まれるよう、読み込みアドレスに版番号を付ける（tools/build_web.py が設定）
const ASSET_VERSION = (document.querySelector('script[src^="app.js"]').getAttribute('src').match(/\?v=.*/) || [''])[0];

const state = {
  doc: null,              // 読み込んだ問題（source / reference などを保持）
  board: new Map(),       // "筋,段" → { side, piece, promoted }
  attackerHand: {},       // 駒id → 枚数
  kinds: STANDARD_KINDS,  // エンジンから得た駒情報
  defenderHand: {},       // 自動算出された玉方の持ち駒
  inputOk: false,
  checking: false,        // 入力検査の途中か
  solveRequested: false,  // 入力検査の途中に「解く」が押されたか
  selected: 'gold',
  kingMove: null,         // 移動中の玉のマス "筋,段"
  placingAttackerKing: false, // 双玉：攻め方の玉を置くマスの選択中
  solving: false,
  result: null,           // 最新の解答（盤面編集で破棄）
  view: null,             // 手順の再生：{ ply, positions }
};

// ---------- エンジン（Web Worker）との通信 ----------
let checkWorker = null;
let checkSeq = 0;
const pending = new Map();

function startCheckWorker() {
  checkWorker = new Worker('worker.js' + ASSET_VERSION);
  checkWorker.onmessage = (e) => {
    const m = e.data;
    if (m.type === 'ready') setEngineState('エンジン準備完了', 'ready');
    else if (m.type === 'init_error') setEngineState('エンジンを読み込めません：' + m.error, 'error');
    else if (m.type === 'result') {
      const cb = pending.get(m.id);
      pending.delete(m.id);
      if (cb) cb(m.result);
      if (m.fatal) startCheckWorker();
    }
  };
}

function callCheck(arg) {
  return callEngine('check', arg);
}

// 入力検査用の Worker でエンジンの関数を呼ぶ（短時間で終わる処理用）
function callEngine(fn, arg) {
  return new Promise((resolve) => {
    const id = ++checkSeq;
    pending.set(id, resolve);
    checkWorker.postMessage({ id, fn, arg });
  });
}

function setEngineState(text, cls) {
  const el = $('engine-state');
  el.textContent = text;
  el.className = 'badge ' + (cls || '');
}

// ---------- 問題データの組み立て ----------
function kindInfo(id) {
  return state.kinds.find((k) => k.id === id) || { id, symbol: '?', promoted_symbol: null, can_promote: false };
}
function symbolOf(piece, promoted) {
  const k = kindInfo(piece);
  return promoted && k.promoted_symbol ? k.promoted_symbol : k.symbol;
}
function customPieces() {
  return (state.doc && state.doc.problem && state.doc.problem.custom_pieces) || [];
}
function inventoryOf(id) {
  if (id in STANDARD_INVENTORY) {
    const si = (state.doc && state.doc.problem && state.doc.problem.standard_inventory) || {};
    return id in si ? si[id] : STANDARD_INVENTORY[id];
  }
  const inv = (state.doc && state.doc.problem && state.doc.problem.custom_inventory) || {};
  return inv[id] || 0;
}

function buildDocument() {
  const base = state.doc ? JSON.parse(JSON.stringify(state.doc)) : {
    format: 'tsume-project', format_version: 1,
    source: { title: '新しい問題', verification_status: 'user_input' },
    problem: { standard_piece_set: 'shogi-standard-v1', custom_pieces: [], custom_inventory: {} },
    reference: { status: 'none', published_mate_plies: null, tree: { children: [] } },
  };
  const rules = Object.assign({}, DEFAULT_RULES, base.problem.rules || {});
  // 攻め方の玉を置くマスの選択中は、まだ置かれていないため「玉なし」として扱う
  rules.attacker_king = findKing('attacker') !== null;
  base.problem.rules = rules;
  base.problem.board = [...state.board.entries()]
    .map(([k, v]) => {
      const [f, r] = k.split(',').map(Number);
      return { square: [f, r], side: v.side, piece: v.piece, promoted: v.promoted };
    })
    .sort((a, b) => a.square[1] - b.square[1] || b.square[0] - a.square[0]);
  base.problem.attacker_hand = Object.fromEntries(Object.entries(state.attackerHand).filter(([, c]) => c > 0));
  if (typeof sakuiReference === 'function') base.reference = sakuiReference(base.reference);
  return base;
}

// エンジンに渡す問題。参考手順（作意）は探索に渡さない決まりであり、
// 手数分の深い入れ子が Worker のスタックを圧迫するため取り除く。
function engineDocument() {
  const d = buildDocument();
  d.reference = { status: 'omitted_for_engine', tree: { children: [] } };
  return d;
}

function loadDocument(doc) {
  state.doc = doc;
  state.board = new Map();
  for (const it of doc.problem.board || []) {
    state.board.set(it.square[0] + ',' + it.square[1], { side: it.side, piece: it.piece, promoted: !!it.promoted });
  }
  state.attackerHand = Object.assign({}, doc.problem.attacker_hand || {});
  state.kingMove = null;
  state.placingAttackerKing = false;
  // 攻め方の玉の有無は、盤上に攻め方の玉があるかで決める
  $('attacker-king').checked = findKing('attacker') !== null;
  const t = doc.source && doc.source.title ? doc.source.title : '';
  const a = doc.source && doc.source.author ? '　' + doc.source.author : '';
  let note = '';
  if (findKing('defender') === null) {
    const k = ensureDefenderKing();
    const [kf, kr] = k.split(',').map(Number);
    // 駒の置かれた問題に玉方の玉がなかった場合だけ知らせる（新しい問題では黙って置く）
    if ((doc.problem.board || []).length) note = '（玉方の玉がなかったため ' + kf + RANK_KANJI[kr - 1] + ' に置きました）';
  }
  $('title').textContent = (t ? '「' + t + '」' + a : '') + note;
  // 特殊駒の表示文字は、エンジンの検査結果が届くまで定義から仮に作る
  state.kinds = STANDARD_KINDS.concat(customPieces().map((c) => ({
    id: c.id, name: c.name, symbol: c.symbol, promoted_symbol: null, can_promote: false,
  })));
  invalidateResult();
  if (typeof sakuiOnLoad === 'function') sakuiOnLoad(doc);
  renderPalette();
  onEdited();
}

// ---------- 盤面の描画 ----------
function renderLabels() {
  $('file-labels').innerHTML = [9, 8, 7, 6, 5, 4, 3, 2, 1].map((f) => '<span>' + f + '</span>').join('');
  $('rank-labels').innerHTML = RANK_KANJI.map((k) => '<span>' + k + '</span>').join('');
}

function currentView() {
  if (state.view) return state.view.positions[state.view.ply];
  return { board: state.board, hands: null, last: null };
}

function renderBoard() {
  const v = currentView();
  const el = $('board');
  el.classList.toggle('viewing', (!!state.view || state.solving) && !state.sakuiInput);
  el.classList.toggle('inputting', !!state.sakuiInput);
  let html = '';
  for (let r = 1; r <= 9; r++) {
    for (let f = 9; f >= 1; f--) {
      const p = v.board.get(f + ',' + r);
      const cls = ['cell'];
      if (p) { cls.push(p.side); if (p.promoted) cls.push('promoted'); }
      if (v.last && v.last[0] === f && v.last[1] === r) cls.push('last');
      if (typeof sakuiCellClass === 'function') cls.push(sakuiCellClass(f, r));
      if (!state.view && state.kingMove === f + ',' + r) cls.push('from');
      const label = f + RANK_KANJI[r - 1];
      html += '<div class="' + cls.join(' ') + '" data-f="' + f + '" data-r="' + r + '" title="' + label + '">' +
        (p ? '<span class="pc">' + esc(symbolOf(p.piece, p.promoted)) + '</span>' : '') + '</div>';
    }
  }
  el.innerHTML = html;
  renderHands();
}

function handText(hand) {
  // 駒の種類の順（一般駒→特殊駒）に並べる
  const order = (id) => {
    const i = state.kinds.findIndex((k) => k.id === id);
    return i < 0 ? 999 : i;
  };
  const parts = Object.entries(hand).filter(([, c]) => c > 0)
    .sort((a, b) => order(a[0]) - order(b[0]))
    .map(([k, c]) => symbolOf(k, false) + (c > 1 ? c : ''));
  return parts.length ? parts.join(' ') : 'なし';
}

// 利用者が入力した文字列を HTML に埋め込むときのエスケープ
function esc(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

function handItems(ids) {
  const locked = state.solving;
  return ids.map((id) => {
    const c = state.attackerHand[id] || 0;
    const a = esc(id);
    return '<span class="hand-item" title="' + esc(kindInfo(id).name || id) + '"><span class="sym">' + esc(symbolOf(id, false)) + '</span>' +
      '<button data-hand="' + a + '" data-d="-1"' + (c <= 0 || locked ? ' disabled' : '') + ' aria-label="減らす">−</button>' +
      '<span class="cnt">' + c + '</span>' +
      '<button data-hand="' + a + '" data-d="1"' + (c >= inventoryOf(id) || locked ? ' disabled' : '') + ' aria-label="増やす">＋</button></span>';
  }).join('');
}

function renderHands() {
  const v = currentView();
  const viewing = !!v.hands;
  $('attacker-hand-view').hidden = !viewing;
  $('attacker-hand-edit').hidden = viewing;
  if (viewing) {
    $('defender-hand').textContent = handText(v.hands.defender);
    $('attacker-hand-view').textContent = handText(v.hands.attacker);
    return;
  }
  $('defender-hand').textContent = state.inputOk ? handText(state.defenderHand) : '—';
  // 一般駒と特殊駒を別の区画に表示する
  $('attacker-hand').innerHTML = handItems(Object.keys(STANDARD_INVENTORY));
  const customIds = customPieces().filter((c) => c.can_drop).map((c) => c.id);
  $('attacker-hand-custom-row').hidden = customIds.length === 0;
  $('attacker-hand-custom').innerHTML = handItems(customIds);
}

function paletteButton(id) {
  const k = kindInfo(id);
  return '<button data-piece="' + esc(id) + '" class="' + (id === state.selected ? 'active' : '') + '" title="' + esc(k.name || id) + '">' +
    esc(k.symbol) + '<span class="sub">' + esc(k.name || id) + '</span></button>';
}

function renderPalette() {
  // 玉は選択欄に出さない（玉方の玉は常に盤上、攻め方の玉は双玉の設定で置く）
  const std = STANDARD_KINDS.map((k) => k.id).filter((id) => id !== 'king');
  const cus = customPieces().map((c) => c.id);
  // 特殊駒があれば、特殊駒枠にはそのどれかが必ず入るようにする
  if (cus.length && !cus.includes(state.selected)) state.selected = cus[0];
  if (!std.includes(state.selected) && !cus.includes(state.selected)) state.selected = 'gold';
  if ($('palette')) $('palette').innerHTML = std.map(paletteButton).join('');
  // 特殊駒の選択欄：選んだ駒が配置の候補の「特殊駒枠」に入る
  $('palette-custom').innerHTML = cus.map(paletteButton).join('');
  if (typeof renderCustomList === 'function') renderCustomList();
  if (typeof renderRadialConfig === 'function') renderRadialConfig();
}

// ---------- 編集 ----------
function selectedSide() {
  const r = document.querySelector('input[name=side]:checked');
  return r ? r.value : 'attacker';
}

function onBoardClick(e, remove) {
  const cell = e.target.closest('.cell');
  if (cell && state.sakuiInput) {
    if (!remove) sakuiBoardClick(Number(cell.dataset.f), Number(cell.dataset.r));
    return;
  }
  if (!cell || state.view || state.solving) return;
  const key = cell.dataset.f + ',' + cell.dataset.r;
  const cur = state.board.get(key);
  // 双玉：攻め方の玉を置くマスの選択
  if (state.placingAttackerKing) {
    if (remove) return;
    if (cur && cur.piece === 'king') { setKingHint('玉のあるマスには置けません。別のマスを選んでください。'); return; }
    state.board.set(key, { side: 'attacker', piece: 'king', promoted: false });
    state.placingAttackerKing = false;
    setKingHint('');
    onEdited();
    return;
  }
  // 玉の移動：玉をクリックしてから移動先をクリックする
  if (state.kingMove) {
    const from = state.kingMove;
    state.kingMove = null;
    if (remove || key === from) { setKingHint(''); renderBoard(); return; }
    if (cur && cur.piece === 'king') { setKingHint('玉のあるマスには移動できません。'); renderBoard(); return; }
    const k = state.board.get(from);
    state.board.delete(from);
    state.board.set(key, k);
    setKingHint('');
    onEdited();
    return;
  }
  if (cur && cur.piece === 'king') {
    if (remove) { setKingHint('玉は削除できません。攻め方の玉は「攻め方の玉あり」を外すと取り除けます。'); return; }
    state.kingMove = key;
    setKingHint((cur.side === 'defender' ? '玉方' : '攻め方') + 'の玉の移動先をクリックしてください（同じマスで取り消し）。');
    renderBoard();
    return;
  }
  const side = selectedSide();
  const piece = state.selected;
  const promoted = !!($('promoted') && $('promoted').checked) && kindInfo(piece).can_promote;
  if (remove || (cur && cur.side === side && cur.piece === piece && cur.promoted === promoted)) {
    state.board.delete(key);
  } else {
    state.board.set(key, { side, piece, promoted });
  }
  onEdited();
}

// 指定した側の玉のマス（"筋,段"）。なければ null。
function findKing(side) {
  for (const [k, v] of state.board) if (v.piece === 'king' && v.side === side) return k;
  return null;
}

// 玉方の玉がなければ 5一（空いていなければ空いているマス）に置き、そのマスを返す。
function ensureDefenderKing() {
  const cur = findKing('defender');
  if (cur) return cur;
  const order = ['5,1'];
  for (let r = 1; r <= 9; r++) for (let f = 9; f >= 1; f--) order.push(f + ',' + r);
  const key = order.find((k) => !state.board.has(k));
  state.board.set(key, { side: 'defender', piece: 'king', promoted: false });
  return key;
}

function setKingHint(text) {
  const el = $('king-hint');
  el.textContent = text;
  el.hidden = !text;
}

function onAttackerKingChange() {
  if ($('attacker-king').checked) {
    if (findKing('attacker')) return;
    state.placingAttackerKing = true;
    state.kingMove = null;
    setKingHint('攻め方の玉を置くマスをクリックしてください。');
    renderBoard();
    return;
  }
  state.placingAttackerKing = false;
  const k = findKing('attacker');
  if (k) state.board.delete(k);
  setKingHint('');
  onEdited();
}

let checkTimer = null;
function onEdited() {
  invalidateResult();
  if (typeof autoOnEdited === 'function') autoOnEdited();
  if (typeof sakuiOnEdited === 'function') sakuiOnEdited();
  renderBoard();
  clearTimeout(checkTimer);
  // 検査中も「解く」は押せるようにしておき、押されたら検査の後で解き始める（solve を参照）
  state.checking = true;
  $('solve-btn').disabled = state.solving;
  // 連続操作をまとめてから入力検査する
  checkTimer = setTimeout(() => runCheck(false), 120);
}

let checkGen = 0;
async function runCheck(retry) {
  const gen = ++checkGen;
  const doc = engineDocument();
  const r = await Promise.race([
    callCheck(doc),
    new Promise((res) => setTimeout(() => res(null), 10000)),
  ]);
  // 後から始めた検査があるときは、古い検査の結果を使わない
  if (gen !== checkGen) return;
  if (r === null) {
    // 応答がない：Worker を作り直す
    checkWorker.terminate();
    pending.clear();
    startCheckWorker();
    if (!retry) {
      // 作り直した Worker で自動的に1回だけ検査し直す
      $('check-status').textContent = 'エンジンの応答が遅いため、作り直して再検査しています…';
      $('check-status').className = 'check-status';
      runCheck(true);
      if (typeof validateSakui === 'function') validateSakui();
      return;
    }
    $('check-status').textContent = 'エンジンが応答しません。盤面を少し編集するか、ページを再読み込みしてください。';
    $('check-status').className = 'check-status ng';
    state.inputOk = false;
    finishCheck();
    return;
  }
  const st = $('check-status');
  if (r.ok) {
    state.inputOk = true;
    state.kinds = r.kinds;
    state.defenderHand = r.defender_hand;
    st.textContent = '入力OK';
    st.className = 'check-status ok';
  } else {
    state.inputOk = false;
    st.textContent = '入力未完了／入力エラー：' + r.error;
    st.className = 'check-status ng';
  }
  renderBoard();
  renderPalette();
  if (typeof autoOnChecked === 'function') autoOnChecked(state.inputOk, r.ok ? '' : r.error);
  finishCheck();
}

// 入力検査の終わり：検査中に「解く」が押されていたら、ここで解き始める
function finishCheck() {
  state.checking = false;
  $('solve-btn').disabled = !state.inputOk || state.solving;
  if (!state.solveRequested) return;
  state.solveRequested = false;
  if (state.inputOk) solve();
  else $('progress').textContent = '入力に誤りがあるため解けません（入力検査の結果を確認してください）';
}

function invalidateResult() {
  // 編集後は以前の結果を現在の結果として表示しない
  state.result = null;
  state.view = null;
  state.line = null;
  state.mainLine = null;  // 古い本手順を KIF の書き出しなどに使わない
  closeSession();
  $('result').innerHTML = '';
  $('progress').textContent = '';
  state.verified = null;
  state.verifyThen = null;
  // 前の問題の手数検証の候補（最初の詰みを含む）も消す。残っていると、解いたときに前の問題の手順を
  // 今の盤面で表示しようとして失敗する（2026-12-04）
  state.verifyCandidate = null;
  if (typeof finishVerify === 'function' && verifyWorker) finishVerify({ ok: true, plies: null, reason: '盤面の編集により中止' });
  if ($('verify-box')) $('verify-box').hidden = true;
  $('moves-panel').hidden = true;
  $('view-note').hidden = true;
  if (typeof renderSakui === 'function') renderSakui();
}

// ---------- 解く ----------
// solveWorker：探索中の Worker。詰みが証明できた場合は、変化手順の問い合わせ用に残す。
let solveWorker = null;
let sessionSeq = 0;
const sessionPending = new Map();

function closeSession() {
  if (solveWorker && !state.solving) {
    solveWorker.terminate();
    solveWorker = null;
  }
  sessionPending.clear();
}

// 解答済みの Worker に問い合わせる（変化手順）
function callSession(fn, arg) {
  return new Promise((resolve) => {
    if (!solveWorker) { resolve({ ok: false, error: '解答の情報がありません。もう一度解いてください。' }); return; }
    const id = 1000 + (++sessionSeq);
    sessionPending.set(id, resolve);
    solveWorker.postMessage({ id, fn, arg });
  });
}

function solve() {
  if (state.solving) return;
  // 盤面を読み込んだ・編集した直後は入力検査の途中（エンジンの起動直後は特に時間がかかる）。
  // 以前はこの間「解く」が押せず、押しても何も起きなかった。押されたことを覚えておき、検査の後で解き始める。
  if (state.checking) {
    state.solveRequested = true;
    $('progress').textContent = '入力を検査中です。終わり次第、解き始めます…';
    return;
  }
  if (!state.inputOk) return;
  const doc = engineDocument();
  const limits = {
    seconds: Math.max(1, Number($('limit-seconds').value) || 300),
    memory_mib: Math.max(16, Number($('limit-memory').value) || 1024),
  };
  invalidateResult();
  if (typeof autoPauseForManual === 'function') autoPauseForManual();
  setSolving(true);
  state.solveStarted = performance.now();
  state.verifyAuto = false;
  state.qualityFirst = false;
  const exclude = currentMudaaiRule() === 'exclude' && typeof runVerify === 'function';
  if (exclude) {
    // 無駄合いを除く規則：品質優先（基準 v3）の手順を先に出し、詰みの確認（無駄合い込みの探索と証明木の検査）はその後に行う。
    // 品質優先は2つの Worker を使うため、詰みの確認と同時に動かすと CPU を取り合い、最善でない手順を返すことがある（2026-12-04）。
    // 手数の検証の欄（確定と検査を選ぶ欄）は画面に出さないので、常にこの順で動かす（2026-12-05）。
    state.qualityFirst = true;
    $('progress').textContent = '品質優先の手順を探索中…（詰みの確認はその後に行います）';
    runVerify({ auto: true, then: () => { if (state.solving && !solveWorker) startSolveWorker(doc, limits); } });
    return;
  }
  startSolveWorker(doc, limits);
}

// 詰みの確認（無駄合い込みの探索と証明木の検査）の Worker を始める
function startSolveWorker(doc, limits) {
  $('progress').textContent = '詰みの確認を開始しています…';
  state.solveStarted = performance.now();
  solveWorker = new Worker('worker.js' + ASSET_VERSION);
  solveWorker.onerror = (e) => {
    finishSolve({ ok: false, error: 'エンジンが異常終了しました：' + (e.message || '不明なエラー') });
  };
  solveWorker.onmessage = (e) => {
    const m = e.data;
    if (m.type === 'progress') {
      $('progress').textContent =
        '探索中：' + fmt(m.nodes) + ' 局面　' + m.elapsed.toFixed(1) + ' 秒　' +
        fmt(Math.round(m.nodes / Math.max(m.elapsed, 1e-9))) + ' 局面/秒\n' +
        '局面表 ' + fmt(m.tt) + ' 件　最大深さ ' + m.depth;
    } else if (m.type === 'init_error') {
      finishSolve({ ok: false, error: m.error });
    } else if (m.type === 'result') {
      if (m.id === 1) {
        finishSolve(m.result);
      } else {
        const cb = sessionPending.get(m.id);
        sessionPending.delete(m.id);
        if (cb) cb(m.result);
      }
    }
  };
  solveWorker.postMessage({ id: 1, fn: 'solve', arg: { document: doc, limits } });
}

function stopSolve() {
  if (state.solving && !solveWorker) {
    // 品質優先の手順を探索中（詰みの確認の前）に止めた：詰みの確認も始めない
    state.verifyThen = null;
    if (typeof finishVerify === 'function' && verifyWorker) finishVerify({ ok: true, plies: null, reason: '利用者による停止' });
    finishSolve({ ok: true, status: 'unknown', reason: '利用者による停止', stopped: true,
      elapsed_seconds: (performance.now() - state.solveStarted) / 1000 });
    return;
  }
  if (!solveWorker) return;
  solveWorker.terminate();
  solveWorker = null;
  finishSolve({ ok: true, status: 'unknown', reason: '利用者による停止', stopped: true,
    elapsed_seconds: (performance.now() - state.solveStarted) / 1000 });
}

function setSolving(on) {
  state.solving = on;
  $('solve-btn').disabled = on || (!state.inputOk && !state.checking);
  $('stop-btn').disabled = !on;
  document.querySelectorAll('#edit-panel input, #edit-panel button, #custom-panel input, #custom-panel button, #attacker-king, #clear-btn, #sample-select, #file-input')
    .forEach((x) => { x.disabled = on; });
  renderBoard();
}

async function finishSolve(r) {
  const keep = r.ok && r.status === 'mate' && r.variations_available;
  if (solveWorker && !keep) { solveWorker.terminate(); solveWorker = null; }
  setSolving(false);
  if (typeof autoOnManualDone === 'function') setTimeout(autoOnManualDone, 0);
  state.result = r;
  const el = $('result');
  if (!r.ok) {
    el.innerHTML = '<div class="status error">入力エラー</div><div class="detail"></div>';
    el.querySelector('.detail').textContent = r.error;
    return;
  }
  const labels = { mate: ['詰み確認', 'mate'], no_mate: ['不詰確認', 'nomate'], unknown: ['未解決', 'unknown'] };
  const [label, cls] = labels[r.status];
  let detail = '';
  if (r.status === 'mate') {
    detail = '証明木を検査済み：' + fmt(r.proof_nodes) + ' 局面（玉方の全応手を含む）';
  } else if (r.status === 'no_mate') {
    detail = '不詰の証拠を検査済み：' + fmt(r.proof_nodes) + ' 局面';
  } else {
    detail = r.reason + '（不詰とは断定していません）';
  }
  if (r.nodes != null) {
    detail += '\n探索 ' + fmt(r.nodes) + ' 局面　' + r.elapsed_seconds.toFixed(1) + ' 秒';
  } else if (r.elapsed_seconds != null) {
    detail += '\n' + r.elapsed_seconds.toFixed(1) + ' 秒で停止';
  }
  el.innerHTML = '<div class="status ' + cls + '"></div><div class="detail"></div><div class="detail" id="line-info"></div>';
  el.querySelector('.status').textContent = label;
  // 詰みのときは手数を大きく添える（2026-12-05、利用者の指示）。品質優先の手順の手数で、最短は確かめていない
  // （確定と検査の手順なら最短・最長を確認済み）。無駄合い込みの探索の手順の手数は、無駄合いを除く規則では表示しない。
  const v = state.verified;
  if (r.status === 'mate' && v && v.plies != null) {
    const p = document.createElement('span');
    p.className = 'plies';
    p.textContent = v.plies + '手詰';
    el.querySelector('.status').appendChild(p);
    const n = document.createElement('div');
    n.className = 'plies-note';
    n.textContent = v.quality
      ? '手数は品質優先の手順のもの（' + verifyRuleName($('verify-rule').value) + '）。最短であることは確かめていません'
      : '攻め方最短・玉方最長を確認済み（' + verifyRuleName($('verify-rule').value) + '）';
    el.querySelector('.status').after(n);
  }
  el.querySelector('.detail').textContent = detail;
  $('progress').textContent = '';
  if (typeof renderVerify === 'function') renderVerify(r);
  if (r.status !== 'mate' || !r.main_line.length) return;
  // 手数の検証は99手まで。探索の手順がそれより長い問題（寿など）は自動の検証をせず、無駄合い込みの手順を表示する
  const tooLong = r.main_line.length > 99;
  const longNote = () => {
    if (currentMudaaiRule() === 'exclude' && tooLong) {
      $('line-info').textContent += '\n無駄合いを除く規則ですが、手順が99手を超えるため（手数の検証の上限）無駄合い込みの手順を表示しています';
    }
  };
  if (currentMudaaiRule() === 'exclude' && !tooLong && typeof runVerify === 'function') {
    // 無駄合いを除く規則（既定）：手数の検証（解くと同時に開始）の候補・確定の手順を表示する。
    // 結果欄を作り直したので、表示中の手順の説明を戻す。
    if (state.verifyAuto && state.verified) {
      showVerifiedLine();
    } else if (state.verifyAuto && state.verifyCandidate) {
      showCandidateLine();
    } else if (state.qualityFirst) {
      // 品質優先の手順は先に探したが得られなかった（もう一度は探さない）
      $('line-info').textContent = '無駄合いを除いた手順（品質優先）は得られませんでした：' +
        $('verify-result').textContent + '\n探索の手順は無駄合い込みのため表示しません';
    } else {
      $('line-info').textContent = '無駄合いを除いた手順を探索中…（探索の手順は無駄合い込みのため表示しません）';
      runVerify({ auto: true });
    }
    return;
  }
  if (keep) {
    // 本手順と各応手の一覧を取得する
    const v = await callSession('variation', { prefix: [] });
    if (v.ok) {
      state.mainLine = v;
      setLine(v, 0);
      longNote();
      return;
    }
  }
  // 変化を問い合わせられない場合は、探索結果の手順だけを表示する
  setLine({ main_line: r.main_line, main_line_text: r.main_line_text, plies: r.plies,
    end_hand_text: r.end_hand_text, alternatives: [] }, 0);
  longNote();
}

// 問題の無駄合いの扱い（exclude：無駄合いを除く／include：無駄合い込み）。読み込んだ問題に指定がなければ除く。
function currentMudaaiRule() {
  const r = state.doc && state.doc.problem && state.doc.problem.rules;
  return r && r.mudaai === 'include' ? 'include' : 'exclude';
}

function fmt(n) {
  return Number(n).toLocaleString('ja-JP');
}

// ---------- 手順の再生と変化 ----------
function cloneHands(h) {
  return { attacker: Object.assign({}, h.attacker), defender: Object.assign({}, h.defender) };
}

function buildPositions(moves) {
  let board = new Map(state.board);
  let hands = { attacker: Object.assign({}, state.attackerHand), defender: Object.assign({}, state.defenderHand) };
  const positions = [{ board, hands, last: null }];
  for (const m of moves) {
    board = new Map(board);
    hands = cloneHands(hands);
    const mine = hands[m.side];
    const to = m.to[0] + ',' + m.to[1];
    if (m.kind === 'drop') {
      mine[m.piece] = (mine[m.piece] || 0) - 1;
      board.set(to, { side: m.side, piece: m.piece, promoted: false });
    } else {
      const from = m.from[0] + ',' + m.from[1];
      const p = board.get(from);
      board.delete(from);
      const cap = board.get(to);
      if (cap) mine[cap.piece] = (mine[cap.piece] || 0) + 1;
      board.set(to, { side: m.side, piece: p.piece, promoted: p.promoted || m.promote });
    }
    positions.push({ board, hands, last: m.to });
  }
  return positions;
}

function sameMove(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

// 表示する手順（本手順または変化）を設定する
function setLine(line, ply) {
  state.line = line;
  state.alts = new Map((line.alternatives || []).map((a) => [a.ply, a.replies]));
  state.view = { kind: 'solution', ply: 0, positions: buildPositions(line.main_line) };
  const main = state.mainLine ? state.mainLine.main_line : line.main_line;
  // 本手順から分かれた最初の手
  let diverge = -1;
  for (let i = 0; i < line.main_line.length; i++) {
    if (!main[i] || !sameMove(main[i], line.main_line[i])) { diverge = i + 1; break; }
  }
  state.diverge = diverge;
  $('moves-panel').hidden = false;
  $('move-list').innerHTML = line.main_line_text.map((t, i) => {
    const p = i + 1;
    const replies = state.alts.get(p);
    const mark = replies && replies.length > 1 ? '<span class="var-mark" title="玉方に別の応手があります">◆' + replies.length + '</span>' : '';
    const cls = diverge > 0 && p >= diverge ? ' class="varied"' : '';
    return '<li data-ply="' + p + '"' + cls + '>' + esc(t) + mark + '</li>';
  }).join('');
  const kind = line.label || (diverge > 0 ? '変化手順（' + diverge + '手目から本手順と異なる）' : '本手順');
  if (!$('line-info')) {
    // 解く前（作品検証の手順など）：説明の欄を結果の欄に作る
    $('result').insertAdjacentHTML('beforeend', '<div class="detail" id="line-info"></div>');
  }
  $('line-info').textContent = line.note ? '表示中：' + kind + '　' + line.plies + '手\n' + line.note : line.verified
    ? '表示中：' + kind + '　' + line.plies + '手（攻め方最短・玉方最長を確認済み）\n駒余り：' + line.end_hand_text
    : '表示中：' + kind + '　' + line.plies + '手（無駄合い込み・最短／最長は未確認）\n' +
      '駒余り（表示手順、最善・最長未確認）：' + line.end_hand_text;
  $('back-to-main').hidden = diverge <= 0;
  $('view-note').hidden = false;
  $('view-note').innerHTML = '解答の再生中（盤面は編集できません）　<button id="back-to-edit" class="btn">編集に戻る</button>';
  $('back-to-edit').onclick = () => {
    state.view = null;
    $('view-note').hidden = true;
    renderBoard();
    renderNav();
  };
  goPly(ply);
  if (typeof renderSakui === 'function') renderSakui();
}

function goPly(n) {
  if (state.view && state.view.kind === 'sakui') { sakuiGo(n); return; }
  if (!state.line) return;
  if (!state.view) state.view = { kind: 'solution', ply: 0, positions: buildPositions(state.line.main_line) };
  const max = state.view.positions.length - 1;
  state.view.ply = Math.max(0, Math.min(max, n));
  $('view-note').hidden = false;
  renderBoard();
  renderNav();
}

function renderNav() {
  const v = state.view;
  const max = state.line ? state.line.main_line.length : 0;
  $('nav-pos').textContent = v ? (v.ply === 0 ? '初形' : v.ply + ' / ' + max + ' 手') : '編集中';
  document.querySelectorAll('#move-list li').forEach((li) => {
    li.classList.toggle('current', !!v && Number(li.dataset.ply) === v.ply);
  });
  scrollListToItem($('move-list'), document.querySelector('#move-list li.current'));
  renderReplies();
}

// 玉方の応手の一覧：表示中の手が玉方の手ならその手、攻め方の手なら次の玉方の手について表示する
function renderReplies() {
  const box = $('replies');
  if (!state.view || !state.line || !state.alts || state.alts.size === 0) { box.hidden = true; return; }
  const p = state.view.ply;
  const target = p > 0 && p % 2 === 0 ? p : p + 1;
  const replies = state.alts.get(target);
  if (!replies) { box.hidden = true; return; }
  box.hidden = false;
  const items = replies
    .slice()
    .sort((a, b) => (b.total || 0) - (a.total || 0))
    .map((r) => {
      const len = r.remaining == null ? '（証明なし）' : '（あと' + r.remaining + '手、計' + r.total + '手）';
      return '<button class="reply' + (r.chosen ? ' chosen' : '') + '" data-reply="' + esc(JSON.stringify(r.move)) + '"' +
        (r.chosen ? ' disabled' : '') + '>' + esc(r.text) + '<small>' + len + (r.chosen ? '・表示中' : '') + '</small></button>';
    }).join('');
  box.innerHTML = '<div class="replies-title">' + target + '手目の玉方の応手（' + replies.length + '通り）</div>' +
    '<div class="reply-list">' + items + '</div>' +
    '<p class="hint">応手を選ぶと、その応手に対する詰み手順を表示します（証明済みの手順から取り出します）。</p>';
}

async function chooseReply(move, ply) {
  const prefix = state.line.main_line.slice(0, ply - 1).concat([move]);
  const v = await callSession('variation', { prefix });
  if (!v.ok) {
    $('line-info').textContent = '変化手順を取得できません：' + v.error;
    return;
  }
  setLine(v, ply);
}

// 手順の一覧の中だけをスクロールして、項目を見える位置に出す。
// scrollIntoView は画面全体までスクロールさせてしまうので使わない。
// 今の手の項目がない（初形）ときは一覧の先頭に戻す。
function scrollListToItem(list, li) {
  if (!list) return;
  if (!li) { list.scrollTop = 0; return; }
  const top = li.offsetTop - list.offsetTop;
  const bottom = top + li.offsetHeight;
  if (top < list.scrollTop) list.scrollTop = top;
  else if (bottom > list.scrollTop + list.clientHeight) list.scrollTop = bottom - list.clientHeight;
}

// ---------- 読み込み・保存 ----------
async function loadSamples() {
  try {
    const list = await (await fetch('problems/index.json')).json();
    const sel = $('sample-select');
    for (const it of list) {
      const o = document.createElement('option');
      o.value = it.file;
      o.textContent = it.title;
      sel.appendChild(o);
    }
  } catch (e) {
    // サンプル一覧がなくても編集・読み込みは使える
  }
}

async function loadSample(file) {
  if (!file) return;
  const doc = await (await fetch('problems/' + file)).json();
  loadDocument(doc);
}

// ファイルに保存する共通の処理。結果は「保存した場所」（ブラウザでは 'download'）、取り消したときは null。
// ブラウザ版はダウンロードとして保存する。デスクトップ版のウィンドウ（WebView2）ではダウンロードが働かないため、
// exe 側の save_file（保存先を選ぶ画面を出して書き込む）に中身を渡す。
async function saveBlob(fileName, blob) {
  if (typeof IS_DESKTOP !== 'undefined' && IS_DESKTOP) {
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let bin = '';
    for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    return window.__TAURI__.core.invoke('save_file', { name: fileName, data: btoa(bin) });
  }
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = fileName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  return 'download';
}

// 保存の結果を「問題」の欄に表示する
function saveStatus(label, result, err) {
  const st = $('save-status');
  if (err) { st.textContent = label + 'を保存できませんでした：' + (err.message || err); st.className = 'check-status ng'; }
  else if (result === null) { st.textContent = label + 'の保存を取り消しました'; st.className = 'check-status'; }
  else if (result === 'download') { st.textContent = label + 'を保存しました（ブラウザのダウンロード先）'; st.className = 'check-status ok'; }
  else { st.textContent = label + 'を保存しました：' + result; st.className = 'check-status ok'; }
}

// 問題の題名から、ファイル名に使える名前を作る
function problemFileBase(doc) {
  return (doc.source && doc.source.title ? doc.source.title : 'problem').replace(/[\\/:*?"<>|]/g, '_').slice(0, 80);
}

async function saveFile() {
  const doc = buildDocument();
  const blob = new Blob([JSON.stringify(doc, null, 2)], { type: 'application/json' });
  try { saveStatus('問題ファイル', await saveBlob(problemFileBase(doc) + '.json', blob)); }
  catch (e) { saveStatus('問題ファイル', null, e); }
}

// ---------- 初期化 ----------
function bind() {
  // 盤面の左ボタン操作（配置・切り替え・移動）は boardedit.js が扱う。ここでは作意入力のクリックだけ。
  $('board').addEventListener('click', (e) => { if (state.sakuiInput) onBoardClick(e, false); });
  $('board').addEventListener('contextmenu', (e) => {
    e.preventDefault();
    if (state.suppressContextMenu) { state.suppressContextMenu = false; return; }
    // 駒のあるマスの右クリックは削除。空きマスの右ボタンは後手の駒の配置（boardedit.js）
    const c = e.target.closest('.cell');
    if (c && state.board.has(c.dataset.f + ',' + c.dataset.r) && !state.view) onBoardClick(e, true);
  });
  for (const pid of ['palette', 'palette-custom'].filter((x) => $(x))) {
    $(pid).addEventListener('click', (e) => {
      const b = e.target.closest('button[data-piece]');
      if (!b) return;
      state.selected = b.dataset.piece;
      renderPalette();
    });
  }
  $('attacker-hand-edit').addEventListener('click', (e) => {
    const b = e.target.closest('button[data-hand]');
    if (!b || state.solving) return;
    const id = b.dataset.hand;
    const c = (state.attackerHand[id] || 0) + Number(b.dataset.d);
    state.attackerHand[id] = Math.max(0, Math.min(inventoryOf(id), c));
    onEdited();
  });
  $('attacker-king').addEventListener('change', onAttackerKingChange);
  $('clear-btn').addEventListener('click', () => {
    // 玉方の玉だけを残し、攻め方の玉・他の駒・持駒を消す
    const dk = findKing('defender');
    const king = dk ? state.board.get(dk) : null;
    state.board = new Map();
    if (king) state.board.set(dk, king); else ensureDefenderKing();
    state.attackerHand = {};
    state.kingMove = null;
    state.placingAttackerKing = false;
    $('attacker-king').checked = false;
    setKingHint('');
    onEdited();
  });
  $('solve-btn').addEventListener('click', solve);
  $('stop-btn').addEventListener('click', stopSolve);
  $('save-btn').addEventListener('click', saveFile);
  $('sample-select').addEventListener('change', (e) => loadSample(e.target.value));
  $('file-input').addEventListener('change', async (e) => {
    const f = e.target.files[0];
    if (!f) return;
    try {
      loadDocument(JSON.parse(await f.text()));
    } catch (err) {
      $('check-status').textContent = 'ファイルを読み込めません：' + err;
      $('check-status').className = 'check-status ng';
    }
    e.target.value = '';
  });
  $('nav-first').addEventListener('click', () => goPly(0));
  $('nav-prev').addEventListener('click', () => goPly((state.view ? state.view.ply : 0) - 1));
  $('nav-next').addEventListener('click', () => goPly((state.view ? state.view.ply : 0) + 1));
  $('nav-last').addEventListener('click', () => goPly(1e9));
  $('replies').addEventListener('click', (e) => {
    const b = e.target.closest('button[data-reply]');
    if (!b || !state.view) return;
    const p = state.view.ply;
    const target = p > 0 && p % 2 === 0 ? p : p + 1;
    chooseReply(JSON.parse(b.dataset.reply), target);
  });
  $('back-to-main').addEventListener('click', () => {
    if (state.mainLine) setLine(state.mainLine, Math.min(state.view ? state.view.ply : 0, state.mainLine.main_line.length));
  });
  $('move-list').addEventListener('click', (e) => {
    const li = e.target.closest('li[data-ply]');
    if (li) goPly(Number(li.dataset.ply));
  });
  document.addEventListener('keydown', (e) => {
    if (!state.view || e.target.tagName === 'INPUT') return;
    if (e.key === 'ArrowRight') goPly(state.view.ply + 1);
    if (e.key === 'ArrowLeft') goPly(state.view.ply - 1);
  });
}

renderLabels();
bind();
startCheckWorker();
loadSamples();
loadDocument({
  format: 'tsume-project', format_version: 1,
  source: { title: '新しい問題', verification_status: 'user_input' },
  problem: { rules: Object.assign({}, DEFAULT_RULES), standard_piece_set: 'shogi-standard-v1',
    custom_pieces: [], custom_inventory: {}, board: [], attacker_hand: {} },
  reference: { status: 'none', published_mate_plies: null, tree: { children: [] } },
});

// ---------- オフライン（仕様 第2節：初回に必要なデータを取得した後はオフラインでも起動・利用できる） ----------
// デスクトップ版（Tauri）のとき真。ファイルはすべて exe に入っているので、オフラインの準備は要らない。
const IS_DESKTOP = !!window.__TAURI__;

(function setupOffline() {
  const el = $('offline-state');
  if (IS_DESKTOP) {
    el.textContent = 'デスクトップ版';
    el.title = 'ネットに接続していなくても使えます';
    el.classList.add('ready');
    return;
  }
  if (!('serviceWorker' in navigator)) {
    el.textContent = 'オフライン非対応';
    el.title = 'このブラウザ（またはファイルを直接開いた状態）ではオフライン用の機能を使えません';
    return;
  }
  navigator.serviceWorker.addEventListener('message', (e) => {
    if (!e.data || e.data.type !== 'offline-status') return;
    const ok = e.data.cached >= e.data.total;
    el.textContent = ok ? 'オフライン準備完了' : 'オフライン準備中（' + e.data.cached + '/' + e.data.total + '）';
    el.title = (ok ? 'ネットに接続していなくても起動・利用できます' : '必要なファイルを取り込み中です') + '（版 ' + e.data.version + '）';
    if (!ok) setTimeout(ask, 1500);
  });
  const ask = () => navigator.serviceWorker.ready.then((reg) => reg.active && reg.active.postMessage({ type: 'offline-status' }));
  navigator.serviceWorker.register('sw.js').then(ask).catch((err) => {
    el.textContent = 'オフライン準備に失敗';
    el.title = String(err);
  });
})();

// ---------- デスクトップ版：新しいタブで開くリンクは、いつものブラウザで開く ----------
// アプリのウィンドウの中では新しいタブを開けないため、Tauri の opener プラグインに渡す。
(function setupDesktopLinks() {
  if (!IS_DESKTOP) return;
  document.addEventListener('click', (e) => {
    const a = e.target.closest && e.target.closest('a[target="_blank"]');
    if (!a || !/^https?:/.test(a.href)) return;
    e.preventDefault();
    window.__TAURI__.core.invoke('plugin:opener|open_url', { url: a.href }).catch((err) => console.error(err));
  });
})();

// ---------- 左の列の欄の折りたたみ（問題・盤面の編集・特殊駒） ----------
(function setupFoldablePanels() {
  const KEY = 'tsume-folded-panels';
  let folded = {};
  try { folded = JSON.parse(localStorage.getItem(KEY) || '{}') || {}; } catch (e) { folded = {}; }
  for (const id of ['problem-panel', 'edit-panel', 'custom-panel']) {
    const panel = $(id);
    const h = panel && panel.querySelector(':scope > h2');
    if (!h) continue;
    panel.classList.add('foldable');
    h.setAttribute('role', 'button');
    h.tabIndex = 0;
    const apply = (c) => {
      panel.classList.toggle('collapsed', c);
      h.setAttribute('aria-expanded', String(!c));
      h.title = c ? 'クリックで開く' : 'クリックで折りたたむ';
    };
    apply(!!folded[id]);
    const toggle = () => {
      const c = !panel.classList.contains('collapsed');
      apply(c);
      folded[id] = c;
      try { localStorage.setItem(KEY, JSON.stringify(folded)); } catch (e) { /* 保存できなくても開閉はできる */ }
    };
    h.addEventListener('click', toggle);
    h.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(); } });
  }
})();
