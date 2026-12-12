// 作意の入力・登録・KIF 読み込み（仕様 17.1）。
// - 盤面で1手ずつ入力する（候補はエンジンが返す合法手。攻め方は王手のみ）
// - AI の解答（表示中の手順）を利用者の操作で作意として登録する（自動で作者の作意とはしない）
// - 標準駒の KIF から盤面・手順を読み込む（未対応の内容は黙って捨てず、注意として表示する）
// 作意は問題データの reference.tree（主手順の木）に保存し、探索には渡さない。
// 作意の検査は「合法手順か・終局が詰みか」までで、玉方の別応手を含む詰みの証明ではない。
'use strict';

state.sakui = { moves: [], source: null, dirty: false, originalRef: null, check: null };
state.sakuiInput = null;

const SAKUI_STATUS = {
  manual: 'user_input',
  ai: 'registered_from_ai',
  kif: 'imported_kif',
};
const SAKUI_LABEL = {
  user_input: '盤面で入力',
  registered_from_ai: 'AIの解答から登録（作者の作意とは限りません）',
  imported_kif: 'KIFから読み込み',
  imported_main_line_only: '文献の手順から取り込み',
  hand_checked: '手作業で確認した手順',
  author_sakui: '作者の作意',
};

// ---------- 問題データとの変換 ----------
function treeToLine(tree) {
  const out = [];
  let n = tree;
  while (n && Array.isArray(n.children) && n.children.length) {
    const m = n.children.find((c) => c.is_main) || n.children[0];
    out.push(m.move);
    n = m;
  }
  return out;
}

function lineToTree(moves) {
  let t = { children: [] };
  for (let i = moves.length - 1; i >= 0; i--) {
    t = { children: [{ is_main: true, move: moves[i], children: t.children }] };
  }
  return t;
}

function sakuiOnLoad(doc) {
  const ref = doc.reference || null;
  state.sakuiInput = null;
  state.sakui = {
    moves: ref && ref.tree ? treeToLine(ref.tree) : [],
    source: ref ? ref.status : null,
    dirty: false,
    originalRef: ref,
    check: null,
  };
}

// 保存用の reference。作意を変更していなければ読み込んだもの（掲載変化を含む）をそのまま残す。
function sakuiReference(baseRef) {
  if (!state.sakui.dirty) return baseRef;
  const prev = state.sakui.originalRef || baseRef || {};
  if (!state.sakui.moves.length) {
    return { status: 'none', published_mate_plies: prev.published_mate_plies == null ? null : prev.published_mate_plies, tree: { children: [] } };
  }
  return {
    status: state.sakui.source,
    published_mate_plies: prev.published_mate_plies == null ? null : prev.published_mate_plies,
    entered_plies: state.sakui.moves.length,
    note: '主手順のみ。合法手順として検査済みだが、玉方の別応手を含む詰みの証明ではない。探索には渡さない。',
    tree: lineToTree(state.sakui.moves),
  };
}

function setSakui(moves, sourceKey) {
  state.sakui.moves = moves.slice();
  state.sakui.source = SAKUI_STATUS[sourceKey] || sourceKey;
  state.sakui.dirty = true;
  validateSakui();
}

// ---------- 検査と表示 ----------
let sakuiTimer = null;
function sakuiOnEdited() {
  if (state.sakuiInput) {
    // 入力中に盤面の条件が変わった場合は入力を取りやめる
    state.sakuiInput = null;
    $('sakui-input-box').hidden = true;
  }
  clearTimeout(sakuiTimer);
  sakuiTimer = setTimeout(validateSakui, 200);
}

async function validateSakui() {
  const moves = state.sakui.moves;
  if (!moves.length) {
    state.sakui.check = null;
    renderSakui();
    return;
  }
  const r = await callEngine('replay', { document: engineDocument(), moves });
  state.sakui.check = r;
  renderSakui();
}

function renderSakui() {
  const st = $('sakui-status');
  const s = state.sakui;
  const label = SAKUI_LABEL[s.source] || '';
  const r = s.check;
  if (!s.moves.length) {
    st.textContent = '作意：未登録';
    st.className = 'check-status';
  } else if (!r) {
    st.textContent = '作意：' + s.moves.length + '手（検査中…）';
    st.className = 'check-status';
  } else if (!r.ok) {
    st.textContent = '作意を検査できません：' + r.error;
    st.className = 'check-status ng';
  } else if (r.error) {
    st.textContent = '作意：' + s.moves.length + '手のうち ' + r.error;
    st.className = 'check-status ng';
  } else if (r.mate) {
    st.textContent = '作意：' + s.moves.length + '手・合法手順、終局は詰み（' + label + '）\n駒余り（作意の終局）：' + r.end_hand_text;
    st.className = 'check-status ok';
  } else if (r.mate_mudaai) {
    st.textContent = '作意：' + s.moves.length + '手・合法手順、終局は以下無駄合い（' + label + '）\n' +
      '玉方の応手は無駄合い（基準 v2）の合駒だけです。無駄合いを除く規則では詰み、含む規則では詰みではありません。\n' +
      '駒余り（作意の終局）：' + r.end_hand_text;
    st.className = 'check-status ok';
  } else {
    st.textContent = '作意：' + s.moves.length + '手・合法手順ですが、終局が詰みではありません（未完）（' + label + '）';
    st.className = 'check-status ng';
  }
  const texts = r && r.ok ? r.texts : [];
  const viewing = state.view && state.view.kind === 'sakui' ? state.view.ply : -1;
  $('sakui-list').innerHTML = s.moves.map((m, i) => {
    const t = i < texts.length ? texts[i] : '（違法または未検査）' + (m.to ? m.to.join('') : '');
    return '<li data-sply="' + (i + 1) + '" class="' + (viewing === i + 1 ? 'current' : '') + '">' + esc(t) + '</li>';
  }).join('');
  $('sakui-from-ai').disabled = !state.line;
  $('sakui-play').disabled = !(r && r.ok && r.played > 0);
  $('sakui-clear').disabled = !s.moves.length;
}

// ---------- 作意の再生 ----------
function sakuiPlay(ply) {
  const r = state.sakui.check;
  if (!r || !r.ok || state.sakuiInput) return;
  const moves = state.sakui.moves.slice(0, r.played);
  state.view = { kind: 'sakui', ply: 0, positions: buildPositions(moves) };
  $('view-note').hidden = false;
  $('view-note').innerHTML = '作意の再生中（盤面は編集できません）　<button id="back-to-edit2" class="btn">編集に戻る</button>';
  $('back-to-edit2').onclick = () => {
    state.view = null;
    $('view-note').hidden = true;
    renderBoard();
    renderSakui();
  };
  sakuiGo(ply || 0);
}

function sakuiGo(n) {
  if (!state.view || state.view.kind !== 'sakui') return;
  state.view.ply = Math.max(0, Math.min(state.view.positions.length - 1, n));
  renderBoard();
  renderSakui();
  scrollListToItem($('sakui-list'), document.querySelector('#sakui-list li.current'));
}

// ---------- 盤面での入力 ----------
async function startSakuiInput() {
  if (state.solving || !state.inputOk) {
    $('sakui-status').textContent = '盤面の入力エラーを直してから作意を入力してください。';
    $('sakui-status').className = 'check-status ng';
    return;
  }
  const r = state.sakui.check;
  const keep = r && r.ok ? state.sakui.moves.slice(0, r.played) : [];
  state.sakuiInput = { moves: keep, info: null, from: null, drop: null, promote: null };
  $('sakui-input-box').hidden = false;
  $('view-note').hidden = false;
  $('view-note').textContent = '作意の入力中：盤上の駒をクリックし、光ったマスをクリックして指します。';
  await refreshSakuiInput();
}

async function refreshSakuiInput() {
  const inp = state.sakuiInput;
  if (!inp) return;
  inp.info = await callEngine('replay', { document: engineDocument(), moves: inp.moves });
  if (!state.sakuiInput) return;
  state.view = { kind: 'sakui-input', ply: inp.moves.length, positions: buildPositions(inp.moves) };
  renderSakuiInput();
  renderBoard();
}

function legalOf() {
  const inp = state.sakuiInput;
  return inp && inp.info && inp.info.ok ? inp.info.legal : [];
}

function renderSakuiInput() {
  const inp = state.sakuiInput;
  const r = inp.info;
  let turn;
  if (!r || !r.ok) turn = '検査できません：' + (r ? r.error : '');
  else if (r.mate) turn = inp.moves.length + '手で詰みました。「入力終了」で作意として登録します。';
  else if (r.no_check) turn = '攻め方に王手がありません（' + (inp.moves.length + 1) + '手目）。「1手戻す」で直してください。';
  else turn = (inp.moves.length + 1) + '手目：' + (r.side === 'attacker' ? '攻め方（王手のみ）' : '玉方') + 'の手番';
  $('sakui-turn').textContent = turn;
  // 持駒から打てる駒
  const drops = [...new Set(legalOf().filter((m) => m.move.kind === 'drop').map((m) => m.move.piece))];
  $('sakui-drops').innerHTML = drops.length
    ? '<span class="hand-sub">打つ：</span>' + drops.map((id) =>
      '<button type="button" data-sdrop="' + esc(id) + '" class="' + (inp.drop === id ? 'active' : '') + '">' + esc(symbolOf(id, false)) + '</button>').join('')
    : '';
  const pr = $('sakui-promote');
  if (inp.promote) {
    pr.hidden = false;
    pr.innerHTML = '成りますか？ <button type="button" data-spro="1">成る</button><button type="button" data-spro="0">成らない</button>';
  } else {
    pr.hidden = true;
    pr.innerHTML = '';
  }
  $('sakui-undo').disabled = inp.moves.length === 0;
  // 入力中の手順を一覧に表示
  const texts = r && r.ok ? r.texts : [];
  $('sakui-list').innerHTML = texts.map((t, i) => '<li class="' + (i === texts.length - 1 ? 'current' : '') + '">' + esc(t) + '</li>').join('');
}

function sameSq(a, f, r) {
  return a && a[0] === f && a[1] === r;
}

function sakuiCellClass(f, r) {
  const inp = state.sakuiInput;
  if (!inp) return '';
  if (sameSq(inp.from, f, r)) return 'from';
  const t = legalOf().some((m) => sameSq(m.move.to, f, r) &&
    ((inp.from && sameSq(m.move.from, inp.from[0], inp.from[1])) || (inp.drop && m.move.kind === 'drop' && m.move.piece === inp.drop)));
  return t ? 'target' : '';
}

function sakuiBoardClick(f, r) {
  const inp = state.sakuiInput;
  if (!inp || !inp.info || !inp.info.ok || inp.promote) return;
  if (inp.from || inp.drop) {
    const cands = legalOf().filter((m) => sameSq(m.move.to, f, r) &&
      ((inp.from && sameSq(m.move.from, inp.from[0], inp.from[1])) || (inp.drop && m.move.kind === 'drop' && m.move.piece === inp.drop)));
    if (cands.length === 1) { playSakuiMove(cands[0].move); return; }
    if (cands.length > 1) {
      // 成・不成の両方が可能
      inp.promote = cands.map((c) => c.move);
      renderSakuiInput();
      return;
    }
  }
  const hasMoves = legalOf().some((m) => sameSq(m.move.from, f, r));
  inp.from = hasMoves ? [f, r] : null;
  inp.drop = null;
  renderSakuiInput();
  renderBoard();
}

function playSakuiMove(move) {
  const inp = state.sakuiInput;
  inp.moves.push(move);
  inp.from = null;
  inp.drop = null;
  inp.promote = null;
  refreshSakuiInput();
}

function finishSakuiInput() {
  const inp = state.sakuiInput;
  if (!inp) return;
  state.sakuiInput = null;
  $('sakui-input-box').hidden = true;
  state.view = null;
  $('view-note').hidden = true;
  setSakui(inp.moves, 'manual');
  renderBoard();
}

// ---------- KIF 読み込み ----------
const KIF_PIECES = {
  '玉': ['king', false], '王': ['king', false], '飛': ['rook', false], '龍': ['rook', true], '竜': ['rook', true],
  '角': ['bishop', false], '馬': ['bishop', true], '金': ['gold', false], '銀': ['silver', false],
  '全': ['silver', true], '成銀': ['silver', true], '桂': ['knight', false], '圭': ['knight', true], '成桂': ['knight', true],
  '香': ['lance', false], '杏': ['lance', true], '成香': ['lance', true], '歩': ['pawn', false], 'と': ['pawn', true],
};
const KANJI_NUM = { '一': 1, '二': 2, '三': 3, '四': 4, '五': 5, '六': 6, '七': 7, '八': 8, '九': 9 };

function kanjiCount(s) {
  if (!s) return 1;
  if (/^\d+$/.test(s)) return Number(s);
  let n = 0;
  if (s.includes('十')) {
    const [a, b] = s.split('十');
    n = (a ? KANJI_NUM[a] : 1) * 10 + (b ? KANJI_NUM[b] : 0);
  } else {
    n = KANJI_NUM[s] || NaN;
  }
  return n;
}

function digitOf(c) {
  if (/[1-9]/.test(c)) return Number(c);
  const z = '１２３４５６７８９'.indexOf(c);
  if (z >= 0) return z + 1;
  return KANJI_NUM[c] || NaN;
}

function decodeKif(buf) {
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(buf);
  } catch (e) {
    return new TextDecoder('shift_jis').decode(buf);
  }
}

function parseHand(text, warnings) {
  const hand = {};
  const t = text.trim();
  if (!t || t === 'なし') return hand;
  for (const tok of t.split(/[\s　]+/)) {
    if (!tok) continue;
    const name = tok[0];
    const kp = KIF_PIECES[name];
    if (!kp || kp[1] || kp[0] === 'king') { warnings.push('持駒「' + tok + '」を読めません'); continue; }
    const n = kanjiCount(tok.slice(1));
    if (!(n > 0)) { warnings.push('持駒「' + tok + '」の枚数を読めません'); continue; }
    hand[kp[0]] = (hand[kp[0]] || 0) + n;
  }
  return hand;
}

function parseKif(text) {
  const warnings = [];
  const lines = text.replace(/\r/g, '').split('\n');
  const board = [];
  let attackerHand = {};
  let defenderHandText = null;
  let title = '';
  let rank = 0;
  let inMoves = false;
  let stopped = false;
  const moves = [];
  let prevTo = null;
  let side = 'attacker';
  for (const raw of lines) {
    const line = raw.replace(/\s+$/, '');
    if (!line || line.startsWith('#')) continue;
    if (line.startsWith('*') || line.startsWith('&')) continue; // コメント
    let m;
    if ((m = line.match(/^(表題|題名|作品名)：(.*)$/))) { title = m[2].trim(); continue; }
    if (!title && (m = line.match(/^棋戦：(.*)$/))) { title = m[1].trim(); continue; }
    if ((m = line.match(/^(先手|下手)の持駒：(.*)$/))) { attackerHand = parseHand(m[2], warnings); continue; }
    if ((m = line.match(/^(後手|上手)の持駒：(.*)$/))) {
      // 残り駒と同じかどうかは、盤面と攻め方の持駒を読み終えてから比べる
      const t = m[2].trim();
      if (t && t !== 'なし' && !t.includes('残り')) defenderHandText = t;
      continue;
    }
    if (line.startsWith('|') && !inMoves) {
      const inner = line.slice(1, line.lastIndexOf('|'));
      rank += 1;
      if (rank > 9) { warnings.push('盤面図の段数が多すぎます'); continue; }
      const cells = [...inner];
      for (let i = 0; i + 1 < cells.length && i / 2 < 9; i += 2) {
        const mark = cells[i];
        const p = cells[i + 1];
        if (p === '・') continue;
        const kp = KIF_PIECES[p];
        const file = 9 - i / 2;
        if (!kp) { warnings.push(file + '筋' + rank + '段の駒「' + p + '」を読めません'); continue; }
        board.push({ square: [file, rank], side: mark === 'v' ? 'defender' : 'attacker', piece: kp[0], promoted: kp[1] });
      }
      continue;
    }
    if (line.startsWith('手合割') && line.includes('平手')) warnings.push('手合割「平手」の指定がありますが、盤面図を優先します');
    if (/^手数[-－]+指手/.test(line)) { inMoves = true; continue; }
    if (line.startsWith('変化：')) { if (!stopped) warnings.push('変化手順は未対応のため、本譜（主手順）だけを読み込みました'); stopped = true; continue; }
    if (stopped) continue;
    if ((m = line.match(/^\s*(\d+)\s+(.*)$/))) {
      inMoves = true;
      const body = m[2].trim();
      if (/^(投了|詰み|中断|不詰|千日手|持将棋|反則|切れ負け|封じ手)/.test(body)) { stopped = true; continue; }
      const mv = body.match(/^(同[\s　]*|([１-９1-9])([一二三四五六七八九1-9]))(成銀|成桂|成香|[玉王飛龍竜角馬金銀全桂圭香杏歩と])(不成|成|打)?(\((\d)(\d)\))?/);
      if (!mv) { warnings.push(m[1] + '手目「' + body + '」を読めません。以降の手順は読み込んでいません'); stopped = true; continue; }
      let to;
      if (mv[1].startsWith('同')) {
        if (!prevTo) { warnings.push(m[1] + '手目の「同」の移動先が不明です'); stopped = true; continue; }
        to = prevTo;
      } else {
        to = [digitOf(mv[2]), digitOf(mv[3])];
      }
      const kp = KIF_PIECES[mv[4]];
      const suffix = mv[5] || '';
      const from = mv[6] ? [Number(mv[7]), Number(mv[8])] : null;
      const drop = suffix === '打' || !from;
      moves.push({
        side, kind: drop ? 'drop' : 'move', piece: kp[0],
        from: drop ? null : from, to, promote: suffix === '成',
      });
      prevTo = to;
      side = side === 'attacker' ? 'defender' : 'attacker';
    }
  }
  if (!board.length) {
    throw new Error('盤面図がありません（平手など盤面図のない対局棋譜は未対応です）');
  }
  if (defenderHandText !== null) {
    // 玉方の持駒は残り駒として自動で決める。書かれた持駒が残り駒と違うときだけ知らせる。
    const rest = Object.assign({}, STANDARD_INVENTORY);
    for (const b of board) if (b.piece in rest) rest[b.piece] -= 1;
    for (const [id, n] of Object.entries(attackerHand)) if (id in rest) rest[id] -= n;
    const given = parseHand(defenderHandText, []);
    const same = Object.keys(rest).every((id) => (given[id] || 0) === Math.max(rest[id], 0));
    if (!same) warnings.push('玉方の持駒の指定（' + defenderHandText + '）は使わず、残り駒として自動計算します');
  }
  return { title, board, attackerHand, moves, warnings };
}

async function importKif(file) {
  const st = $('kif-status');
  try {
    const text = decodeKif(await file.arrayBuffer());
    const k = parseKif(text);
    const doc = {
      format: 'tsume-project', format_version: 1,
      source: { title: k.title || file.name.replace(/\.[^.]+$/, ''), imported_from: file.name, verification_status: 'imported_kif' },
      problem: {
        rules: Object.assign({}, DEFAULT_RULES, { attacker_king: k.board.some((b) => b.piece === 'king' && b.side === 'attacker') }),
        standard_piece_set: 'shogi-standard-v1', custom_pieces: [], custom_inventory: {},
        board: k.board, attacker_hand: k.attackerHand,
      },
      reference: { status: 'none', published_mate_plies: null, tree: { children: [] } },
    };
    loadDocument(doc);
    if (k.moves.length) setSakui(k.moves, 'kif');
    st.textContent = 'KIF「' + file.name + '」を読み込みました（盤面・手順 ' + k.moves.length + '手）' +
      (k.warnings.length ? '\n注意：' + k.warnings.join('\n注意：') : '');
    st.className = 'check-status ' + (k.warnings.length ? 'ng' : 'ok');
  } catch (e) {
    st.textContent = 'KIF を読み込めません：' + e.message;
    st.className = 'check-status ng';
  }
}

// ---------- KIF 書き出し ----------
// 標準駒だけの問題を KIF にする。手順は作意があれば作意、無ければ AI が見つけた本手順。
// 文字コードは UTF-8 とし、先頭の「#KIF version=2.0 encoding=UTF-8」で読み手のソフトに知らせる。
const KIF_ZEN = '０１２３４５６７８９';
const KIF_HAND_ORDER = ['rook', 'bishop', 'gold', 'silver', 'knight', 'lance', 'pawn'];
const KIF_BASIC = { king: '玉', rook: '飛', bishop: '角', gold: '金', silver: '銀', knight: '桂', lance: '香', pawn: '歩' };
const KIF_PROMOTED = { rook: '龍', bishop: '馬', silver: '成銀', knight: '成桂', lance: '成香', pawn: 'と' };
const KIF_PROMOTED_CELL = { rook: '龍', bishop: '馬', silver: '全', knight: '圭', lance: '杏', pawn: 'と' };

function kanjiNumber(n) {
  const d = ['', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
  return n >= 10 ? (n >= 20 ? d[Math.floor(n / 10)] : '') + '十' + d[n % 10] : d[n];
}

function kifHand(hand) {
  const parts = [];
  for (const id of KIF_HAND_ORDER) {
    const n = hand[id] || 0;
    if (n > 0) parts.push(KIF_BASIC[id] + (n > 1 ? kanjiNumber(n) : ''));
  }
  return parts.length ? parts.join('　') + '　' : 'なし';
}

// 特殊駒を含むときは、その駒の名前を返す（KIF では表せない）
function kifUnsupportedPiece() {
  const std = (id) => id in KIF_BASIC;
  for (const v of state.board.values()) if (!std(v.piece)) return kindInfo(v.piece).name || v.piece;
  for (const [id, n] of Object.entries(state.attackerHand)) if (n > 0 && !std(id)) return kindInfo(id).name || id;
  return null;
}

function kifMoveText(m, before, prevTo) {
  const to = m.to[0] === (prevTo && prevTo[0]) && m.to[1] === (prevTo && prevTo[1])
    ? '同　' : KIF_ZEN[m.to[0]] + RANK_KANJI[m.to[1] - 1];
  if (m.kind === 'drop') return to + KIF_BASIC[m.piece] + '打';
  const p = before.get(m.from[0] + ',' + m.from[1]);
  const name = p.promoted ? KIF_PROMOTED[p.piece] : KIF_BASIC[p.piece];
  let suffix = '';
  if (m.promote) suffix = '成';
  else if (!p.promoted && p.piece in KIF_PROMOTED) {
    // 成れる場所での成らずは「不成」と書く（攻め方は1〜3段、玉方は7〜9段が敵陣）
    const zone = (r) => (m.side === 'attacker' ? r <= 3 : r >= 7);
    if (zone(m.from[1]) || zone(m.to[1])) suffix = '不成';
  }
  return to + name + suffix + '(' + m.from[0] + m.from[1] + ')';
}

function buildKif() {
  const bad = kifUnsupportedPiece();
  if (bad) throw new Error('特殊駒「' + bad + '」を含むため KIF では保存できません。「保存」（JSON）を使ってください');
  if (!state.inputOk) throw new Error('入力に誤りがあるか検査中のため、玉方の持駒が決まっていません');
  const doc = buildDocument();
  let moves = state.sakui && state.sakui.moves.length ? state.sakui.moves : [];
  let source = '作意';
  // 編集で結果が消えた後（state.line が null）は、古い手順を使わない
  const ai = state.line ? (state.mainLine || state.line) : null;
  if (!moves.length && ai && ai.main_line && ai.main_line.length) {
    moves = ai.main_line;
    source = 'AI の手順';
  }
  const out = ['#KIF version=2.0 encoding=UTF-8', '# ---- 詰将棋AI（https://github.com/fiss-vinbows/TsumeShogi-master） ----'];
  if (doc.source && doc.source.title) out.push('表題：' + doc.source.title);
  out.push('後手の持駒：' + kifHand(state.defenderHand || {}));
  out.push('  ９ ８ ７ ６ ５ ４ ３ ２ １');
  out.push('+---------------------------+');
  for (let r = 1; r <= 9; r++) {
    let row = '|';
    for (let f = 9; f >= 1; f--) {
      const v = state.board.get(f + ',' + r);
      if (!v) { row += ' ・'; continue; }
      row += (v.side === 'defender' ? 'v' : ' ') + (v.promoted ? KIF_PROMOTED_CELL[v.piece] : KIF_BASIC[v.piece]);
    }
    out.push(row + '|' + RANK_KANJI[r - 1]);
  }
  out.push('+---------------------------+');
  out.push('先手の持駒：' + kifHand(state.attackerHand));
  out.push('先手番');
  if (moves.length) {
    out.push('手数----指手---------消費時間--');
    const positions = buildPositions(moves);
    let prevTo = null;
    moves.forEach((m, i) => {
      out.push(String(i + 1).padStart(4, ' ') + ' ' + kifMoveText(m, positions[i].board, prevTo));
      prevTo = m.to;
    });
    out.push(String(moves.length + 1).padStart(4, ' ') + ' 詰み');
    out.push('まで' + moves.length + '手で詰み');
  }
  return { text: out.join('\r\n') + '\r\n', plies: moves.length, source, base: problemFileBase(doc) };
}

async function saveKif() {
  let k;
  try { k = buildKif(); } catch (e) { saveStatus('KIF', null, e); return; }
  const label = 'KIF（' + (k.plies ? k.source + ' ' + k.plies + '手' : '盤面のみ') + '）';
  try { saveStatus(label, await saveBlob(k.base + '.kif', new Blob([k.text], { type: 'text/plain' }))); }
  catch (e) { saveStatus(label, null, e); }
}

// ---------- 初期化 ----------
(function bindSakui() {
  $('save-kif-btn').addEventListener('click', saveKif);
  $('sakui-input').addEventListener('click', startSakuiInput);
  $('sakui-undo').addEventListener('click', () => {
    if (!state.sakuiInput || !state.sakuiInput.moves.length) return;
    state.sakuiInput.moves.pop();
    state.sakuiInput.from = state.sakuiInput.drop = state.sakuiInput.promote = null;
    refreshSakuiInput();
  });
  $('sakui-done').addEventListener('click', finishSakuiInput);
  $('sakui-drops').addEventListener('click', (e) => {
    const b = e.target.closest('[data-sdrop]');
    if (!b || !state.sakuiInput) return;
    const inp = state.sakuiInput;
    inp.drop = inp.drop === b.dataset.sdrop ? null : b.dataset.sdrop;
    inp.from = null;
    renderSakuiInput();
    renderBoard();
  });
  $('sakui-promote').addEventListener('click', (e) => {
    const b = e.target.closest('[data-spro]');
    const inp = state.sakuiInput;
    if (!b || !inp || !inp.promote) return;
    const want = b.dataset.spro === '1';
    const m = inp.promote.find((x) => x.promote === want);
    inp.promote = null;
    if (m) playSakuiMove(m);
  });
  $('sakui-from-ai').addEventListener('click', () => {
    if (!state.line) return;
    setSakui(state.line.main_line, 'ai');
  });
  $('sakui-play').addEventListener('click', () => sakuiPlay(0));
  $('sakui-clear').addEventListener('click', () => {
    const b = $('sakui-clear');
    if (!b.dataset.armed) {
      b.dataset.armed = '1';
      b.textContent = '本当に消去';
      setTimeout(() => { b.dataset.armed = ''; b.textContent = '消去'; }, 4000);
      return;
    }
    b.dataset.armed = '';
    b.textContent = '消去';
    if (state.view && state.view.kind === 'sakui') { state.view = null; $('view-note').hidden = true; renderBoard(); }
    setSakui([], 'manual');
  });
  $('sakui-list').addEventListener('click', (e) => {
    const li = e.target.closest('li[data-sply]');
    if (!li || state.sakuiInput) return;
    if (!state.view || state.view.kind !== 'sakui') sakuiPlay(Number(li.dataset.sply));
    else sakuiGo(Number(li.dataset.sply));
  });
  $('kif-input').addEventListener('change', async (e) => {
    const f = e.target.files[0];
    if (f) await importKif(f);
    e.target.value = '';
  });
  renderSakui();
})();
