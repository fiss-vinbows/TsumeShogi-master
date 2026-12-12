// 特殊駒の作成・編集・削除と登録一覧（仕様 第5節・17.2）。
// 能力はエンジンと同じ形式（movement の要素：leap / ray）で問題データに保存する。
// 方向・オフセットは所有者から見た [右, 前]。プレビューは攻め方の駒（上が前）で表示する。
'use strict';

const LIBRARY_KEY = 'tsume.customPieceLibrary.v1';
const DIRS8 = [[-1, 1], [0, 1], [1, 1], [-1, 0], null, [1, 0], [-1, -1], [0, -1], [1, -1]];
const ARROWS = ['↖', '↑', '↗', '←', '', '→', '↙', '↓', '↘'];
const PURPOSE_LABEL = { both: '移動・取り', quiet: '移動のみ', capture: '取りのみ' };

let draft = null; // 編集中の駒

// ---------- 問題データとの変換 ----------
function problemOf() {
  const p = state.doc.problem;
  p.custom_pieces = p.custom_pieces || [];
  p.custom_inventory = p.custom_inventory || {};
  return p;
}

const PROMO_LABEL = { none: '成れない', add: '追加型', replace: '消失型' };

// 能力要素（JSON）⇔ 編集用の形式
function elemsToDraft(list) {
  return (list || []).map((m) => m.type === 'leap'
    ? { type: 'leap', purpose: m.purpose, offsets: new Set(m.offsets.map((o) => o.join(','))) }
    : {
      type: 'ray', purpose: m.purpose, dirs: new Set(m.directions.map((o) => o.join(','))),
      min: m.min_steps || 1, max: m.max_steps == null ? '' : m.max_steps,
      screens: m.intervening_pieces ? m.intervening_pieces.exact_count : 0,
    });
}

function elemsFromDraft(list) {
  return list.map((e) => e.type === 'leap'
    ? { type: 'leap', offsets: [...e.offsets].map((s) => s.split(',').map(Number)), purpose: e.purpose }
    : {
      type: 'ray', directions: [...e.dirs].map((s) => s.split(',').map(Number)),
      min_steps: Number(e.min) || 1, max_steps: e.max === '' ? null : Number(e.max),
      purpose: e.purpose, intervening_pieces: { exact_count: Number(e.screens) || 0, owner: 'either' },
    });
}

function toDraft(def, count) {
  const pr = def && def.promotion && def.promotion.type !== 'none' ? def.promotion : null;
  return {
    id: def ? def.id : null,
    name: def ? def.name : '',
    symbol: def ? def.symbol : '',
    count: count == null ? 2 : count,
    can_drop: def ? def.can_drop !== false : true,
    elems: def ? elemsToDraft(def.movement) : [],
    promo: pr ? pr.type : 'none',
    psymbol: pr ? pr.symbol || '' : '',
    pelems: pr ? elemsToDraft(pr.movement) : [],
    // 一般駒の総枚数（この問題の設定）。保存時に問題へ反映する。
    std: Object.assign({}, STANDARD_INVENTORY, (state.doc.problem.standard_inventory || {})),
  };
}

function fromDraft(d) {
  const def = {
    id: d.id,
    name: d.name,
    symbol: d.symbol,
    promotion_to: null,
    captured_as: d.id,
    can_drop: d.can_drop,
    movement: elemsFromDraft(d.elems),
  };
  if (d.promo !== 'none') {
    def.promotion = { type: d.promo, symbol: d.psymbol, movement: elemsFromDraft(d.pelems) };
  }
  return def;
}

function elemsSummary(list) {
  return list.map((m) => {
    if (m.type === 'leap') return '跳躍' + m.offsets.length + '箇所（' + PURPOSE_LABEL[m.purpose] + '）';
    const s = m.intervening_pieces && m.intervening_pieces.exact_count ? '・間に' + m.intervening_pieces.exact_count + '枚' : '';
    const d = m.max_steps ? m.max_steps + 'マスまで' : '';
    return '直線' + m.directions.length + '方向' + (d ? '・' + d : '') + s + '（' + PURPOSE_LABEL[m.purpose] + '）';
  }).join('＋');
}

function summary(def) {
  let t = elemsSummary(def.movement) + (def.can_drop === false ? '／打てない' : '');
  const pr = def.promotion;
  if (pr && pr.type !== 'none') {
    t += '／成り：' + PROMO_LABEL[pr.type] + '「' + pr.symbol + '」' + (pr.type === 'add' ? '＋' : '→') + elemsSummary(pr.movement);
  }
  return t;
}

// エンジンの検査結果を待たずに、表示用の駒情報へ反映する
function refreshKinds() {
  const customs = problemOf().custom_pieces.map((c) => {
    const pr = c.promotion && c.promotion.type !== 'none' ? c.promotion : null;
    return { id: c.id, name: c.name, symbol: c.symbol, promoted_symbol: pr ? pr.symbol : null, can_promote: !!pr };
  });
  state.kinds = state.kinds.filter((k) => STANDARD_KINDS.some((s) => s.id === k.id)).concat(customs);
}

// ---------- 特殊駒の一覧 ----------
function renderCustomList() {
  if (!state.doc) return;
  renderStdInv();
  const p = problemOf();
  const locked = state.solving;
  $('custom-list').innerHTML = p.custom_pieces.map((c) =>
    '<div class="ci" data-id="' + esc(c.id) + '">' +
    '<span class="sym">' + esc(c.symbol) + '</span>' +
    '<span class="nm">' + esc(c.name) + '<small>' + esc(summary(c)) + '</small></span>' +
    '<label title="盤上と双方の持ち駒の合計">総枚数 <input type="number" min="0" max="40" data-count value="' + (p.custom_inventory[c.id] || 0) + '"' + (locked ? ' disabled' : '') + '></label>' +
    '<button class="btn small" data-edit' + (locked ? ' disabled' : '') + '>編集</button>' +
    '<button class="btn small danger" data-del' + (locked ? ' disabled' : '') + '>削除</button>' +
    '</div>').join('');
}

// ---------- 一般駒の総枚数（減らす指定） ----------
function renderStdInv() {
  const si = problemOf().standard_inventory || {};
  const locked = state.solving;
  $('std-inv').innerHTML = Object.entries(STANDARD_INVENTORY).map(([id, max]) => {
    const v = id in si ? si[id] : max;
    return '<label class="' + (v < max ? 'changed' : '') + '" title="通常 ' + max + ' 枚">' + esc(symbolOf(id, false)) +
      ' <input type="number" min="0" max="' + max + '" data-std="' + id + '" value="' + v + '"' + (locked ? ' disabled' : '') + '></label>';
  }).join('');
}

function onStdInvChange(e) {
  const inp = e.target.closest('[data-std]');
  if (!inp) return;
  const id = inp.dataset.std;
  const max = STANDARD_INVENTORY[id];
  const n = Math.max(0, Math.min(max, Math.floor(Number(inp.value) || 0)));
  const p = problemOf();
  p.standard_inventory = p.standard_inventory || {};
  if (n === max) delete p.standard_inventory[id]; else p.standard_inventory[id] = n;
  if (Object.keys(p.standard_inventory).length === 0) delete p.standard_inventory;
  // 攻め方の持駒が総枚数を超えないようにする
  if ((state.attackerHand[id] || 0) > n) state.attackerHand[id] = n;
  renderStdInv();
  onEdited();
}

function onCustomListClick(e) {
  const row = e.target.closest('.ci');
  if (!row || state.solving) return;
  const id = row.dataset.id;
  const p = problemOf();
  const def = p.custom_pieces.find((c) => c.id === id);
  if (e.target.closest('[data-edit]')) openEditor(def);
  const del = e.target.closest('[data-del]');
  if (del) {
    // 画面内で確認する：1回目は確認表示、2回目で削除（ブラウザ標準の確認ダイアログは
    // 環境によって表示されず、常に取り消し扱いになることがあるため使わない）
    if (!del.dataset.armed) {
      const used = [...state.board.values()].some((v) => v.piece === id) || (state.attackerHand[id] || 0) > 0;
      del.dataset.armed = '1';
      del.textContent = '本当に削除';
      row.querySelector('.nm small').textContent = used
        ? '盤上・持ち駒にあるこの駒も取り除かれます。もう一度押すと削除します。'
        : 'もう一度押すと削除します。';
      setTimeout(() => { if (del.isConnected && del.dataset.armed) renderCustomList(); }, 5000);
      return;
    }
    p.custom_pieces = p.custom_pieces.filter((c) => c.id !== id);
    delete p.custom_inventory[id];
    for (const [k, v] of [...state.board]) if (v.piece === id) state.board.delete(k);
    delete state.attackerHand[id];
    if (state.selected === id) state.selected = 'gold';
    refreshKinds();
    renderPalette();
    onEdited();
  }
}

function onCustomListChange(e) {
  const inp = e.target.closest('[data-count]');
  if (!inp) return;
  const id = inp.closest('.ci').dataset.id;
  const n = Math.max(0, Math.min(40, Math.floor(Number(inp.value) || 0)));
  inp.value = n;
  problemOf().custom_inventory[id] = n;
  onEdited();
}

// ---------- 作成・編集画面 ----------
function openEditor(def) {
  const p = problemOf();
  draft = toDraft(def, def ? p.custom_inventory[def.id] || 0 : 2);
  $('piece-dialog-title').textContent = def ? '特殊駒の編集：' + def.name : '特殊駒の作成';
  $('pd-error').textContent = '';
  if (!def) applyPreset('queen', true);
  syncDraftToForm();
  $('piece-dialog').showModal();
}

// 編集用の値をフォームへ反映して再描画する
function syncDraftToForm() {
  $('pd-name').value = draft.name;
  $('pd-symbol').value = draft.symbol;
  $('pd-count').value = draft.count;
  $('pd-drop').checked = draft.can_drop;
  document.querySelectorAll('input[name=pd-promo]').forEach((r) => { r.checked = r.value === draft.promo; });
  $('pd-psymbol').value = draft.psymbol;
  renderPromoBox();
  renderDraftStd();
  renderElems();
}

function knightOffsets() {
  return new Set(['1,2', '-1,2', '1,-2', '-1,-2', '2,1', '-2,1', '2,-1', '-2,-1']);
}

function applyPreset(name, keepName) {
  const presets = {
    queen: { name: 'クイーン', symbol: '妃', elems: [{ type: 'ray', purpose: 'both', dirs: allDirs(), min: 1, max: '', screens: 0 }] },
    cannon: {
      name: '砲', symbol: '砲', elems: [
        { type: 'ray', purpose: 'quiet', dirs: orthDirs(), min: 1, max: '', screens: 0 },
        { type: 'ray', purpose: 'capture', dirs: orthDirs(), min: 1, max: '', screens: 1 },
      ],
    },
    // チェスのナイト：縦横に2・1マスの跳躍8方向。代わりに桂馬4枚を除外する。
    knight: {
      name: '騎士', symbol: '騎', elems: [{ type: 'leap', purpose: 'both', offsets: knightOffsets() }],
      std: { knight: 0 },
    },
    knightrook: {
      name: '飛桂', symbol: '馳', elems: [
        { type: 'ray', purpose: 'both', dirs: orthDirs(), min: 1, max: '', screens: 0 },
        { type: 'leap', purpose: 'both', offsets: new Set(['1,2', '-1,2']) },
      ],
    },
  };
  const pr = presets[name];
  draft.elems = pr.elems;
  draft.promo = 'none';
  draft.psymbol = '';
  draft.pelems = [];
  // 一般駒の総枚数：この問題の現在の設定を基準に、ひな形の指定を上書きする
  draft.std = Object.assign({}, STANDARD_INVENTORY, (state.doc.problem.standard_inventory || {}), pr.std || {});
  if (!keepName || !draft.name) {
    draft.name = pr.name;
    draft.symbol = pr.symbol;
  }
  if ($('piece-dialog').open || keepName) syncDraftToForm();
}

function allDirs() {
  return new Set(DIRS8.filter(Boolean).map((d) => d.join(',')));
}
function orthDirs() {
  return new Set(['0,1', '0,-1', '1,0', '-1,0']);
}

function listOf(name) {
  return name === 'promo' ? draft.pelems : draft.elems;
}

function purposeSelect(list, i, v) {
  return '<select data-list="' + list + '" data-i="' + i + '" data-k="purpose">' +
    Object.entries(PURPOSE_LABEL).map(([k, l]) => '<option value="' + k + '"' + (k === v ? ' selected' : '') + '>' + l + '</option>').join('') +
    '</select>';
}

function renderElemList(listName, container, sym) {
  const list = listOf(listName);
  const a = 'data-list="' + listName + '" ';
  $(container).innerHTML = list.map((e, i) => {
    const head = '<div class="pe-head"><strong>' + (i + 1) + '. ' + (e.type === 'leap' ? '跳躍・1マス移動' : '直線（走り）') + '</strong>' +
      purposeSelect(listName, i, e.purpose) + '<span class="grow"></span>' +
      '<button type="button" class="btn small danger" ' + a + 'data-i="' + i + '" data-remove>削除</button></div>';
    if (e.type === 'leap') {
      let g = '<div class="ogrid" title="着地点をクリックで指定（上が前）">';
      for (let row = 0; row < 9; row++) {
        for (let col = 0; col < 9; col++) {
          const r = col - 4, f = 4 - row;
          if (r === 0 && f === 0) { g += '<div class="center">' + sym + '</div>'; continue; }
          const key = r + ',' + f;
          g += '<div ' + a + 'data-i="' + i + '" data-off="' + key + '" class="' + (e.offsets.has(key) ? 'on' : '') + '"></div>';
        }
      }
      return '<div class="pe">' + head + '<p class="hint">着地点をクリックで指定します（駒を飛び越えられます）。上が前。</p>' + g + '</div></div>';
    }
    let d = '<div class="dgrid">';
    DIRS8.forEach((dir, k) => {
      if (!dir) { d += '<div class="center">' + sym + '</div>'; return; }
      const key = dir.join(',');
      d += '<button type="button" ' + a + 'data-i="' + i + '" data-dir="' + key + '" class="' + (e.dirs.has(key) ? 'on' : '') + '">' + ARROWS[k] + '</button>';
    });
    d += '</div>';
    const opts = '<div class="opts">' +
      '<label>最小距離 <input type="number" min="1" max="8" ' + a + 'data-i="' + i + '" data-k="min" value="' + e.min + '"> マス</label>' +
      '<label>最大距離 <input type="number" min="1" max="8" ' + a + 'data-i="' + i + '" data-k="max" value="' + e.max + '" placeholder="端まで"> マス</label>' +
      '<label>経路上に必要な駒 <input type="number" min="0" max="7" ' + a + 'data-i="' + i + '" data-k="screens" value="' + e.screens + '"> 枚</label>' +
      '<span class="hint">通常の走り駒は0枚、砲の取りは1枚（敵味方を問わない）。</span></div>';
    return '<div class="pe">' + head + '<div class="pe-ray">' + d + opts + '</div></div>';
  }).join('') || '<p class="hint">動きの要素を追加してください。</p>';
}

function renderElems() {
  renderElemList('base', 'pd-elems', esc($('pd-symbol').value || '?'));
  if (draft.promo !== 'none') renderElemList('promo', 'pd-pelems', esc($('pd-psymbol').value || '?'));
  renderPreview();
}

function renderPromoBox() {
  const on = draft.promo !== 'none';
  $('pd-promo-box').hidden = !on;
  $('pd-promo-title').textContent = draft.promo === 'add'
    ? '成った後に加わる動き（通常の動きはそのまま残る）'
    : '成った後の動き（通常の動きは消え、この動きだけになる）';
  document.querySelectorAll('input[name=pd-view]').forEach((r) => { r.disabled = !on; });
  if (!on) document.querySelector('input[name=pd-view][value=base]').checked = true;
}

// 一般駒の総枚数（この駒の代わりに減らす）
function renderDraftStd() {
  $('pd-std').innerHTML = Object.entries(STANDARD_INVENTORY).map(([id, max]) => {
    const v = draft.std[id];
    return '<label class="' + (v < max ? 'changed' : '') + '" title="通常 ' + max + ' 枚">' + esc(symbolOf(id, false)) +
      ' <input type="number" min="0" max="' + max + '" data-dstd="' + id + '" value="' + v + '"></label>';
  }).join('');
}

// プレビューで表示する動き（成る前／成った後）
function previewElems() {
  const v = document.querySelector('input[name=pd-view]:checked');
  if (!v || v.value !== 'promo' || draft.promo === 'none') return { list: draft.elems, sym: $('pd-symbol').value };
  const list = draft.promo === 'add' ? draft.elems.concat(draft.pelems) : draft.pelems;
  return { list, sym: $('pd-psymbol').value };
}

function renderPreview() {
  const pv = previewElems();
  const sym = esc(pv.sym || '?');
  let html = '';
  for (let row = 0; row < 9; row++) {
    for (let col = 0; col < 9; col++) {
      const r = col - 4, f = 4 - row;
      if (r === 0 && f === 0) { html += '<div class="center">' + sym + '</div>'; continue; }
      let quiet = false, cap = false, screen = false;
      for (const e of pv.list) {
        const pq = e.purpose !== 'capture', pc = e.purpose !== 'quiet';
        if (e.type === 'leap') {
          if (e.offsets.has(r + ',' + f)) { quiet = quiet || pq; cap = cap || pc; }
          continue;
        }
        for (const key of e.dirs) {
          const [dr, df] = key.split(',').map(Number);
          // (r, f) = k × (dr, df) となる k ≥ 1 を求める
          const k = dr !== 0 ? r / dr : (r === 0 && df !== 0 ? f / df : NaN);
          if (!Number.isInteger(k) || k < 1 || dr * k !== r || df * k !== f) continue;
          const min = Number(e.min) || 1, max = e.max === '' ? 99 : Number(e.max);
          const sc = Number(e.screens) || 0;
          if (k < Math.max(min, sc + 1) || k > max) continue;
          if (sc === 0) { quiet = quiet || pq; cap = cap || pc; } else screen = true;
        }
      }
      let mk = '', cls = '';
      if (quiet && cap) { mk = '●'; cls = 'both'; }
      else if (quiet) { mk = '○'; cls = 'quiet'; }
      else if (cap) { mk = '×'; cls = 'cap'; }
      else if (screen) { mk = '◇'; cls = 'screen'; }
      // 移動のみのマスでも、間に駒があれば取れる場合は ◇ を添える
      if (screen && mk && mk !== '◇' && !cap) mk += '<sup class="screen">◇</sup>';
      html += '<div class="' + cls + '">' + mk + '</div>';
    }
  }
  $('pd-preview').innerHTML = html;
}

function onElemsClick(e) {
  const t = e.target.closest('[data-i][data-list]');
  if (!t) return;
  const list = listOf(t.dataset.list);
  const el = list[Number(t.dataset.i)];
  if (t.hasAttribute('data-remove')) {
    list.splice(Number(t.dataset.i), 1);
  } else if (t.dataset.off) {
    el.offsets.has(t.dataset.off) ? el.offsets.delete(t.dataset.off) : el.offsets.add(t.dataset.off);
  } else if (t.dataset.dir) {
    el.dirs.has(t.dataset.dir) ? el.dirs.delete(t.dataset.dir) : el.dirs.add(t.dataset.dir);
  } else {
    return;
  }
  renderElems();
}

function onElemsInput(e) {
  const t = e.target.closest('[data-k][data-list]');
  if (!t) return;
  listOf(t.dataset.list)[Number(t.dataset.i)][t.dataset.k] = t.value;
  renderPreview();
}

function validateElems(list, what) {
  if (!list.length) return what + 'の要素を1つ以上追加してください。';
  for (const [i, e] of list.entries()) {
    const n = what + 'の' + (i + 1) + '番目';
    if (e.type === 'leap' && e.offsets.size === 0) return n + 'の跳躍に着地点がありません。';
    if (e.type === 'ray') {
      if (e.dirs.size === 0) return n + 'の直線に方向がありません。';
      const min = Number(e.min), max = e.max === '' ? null : Number(e.max);
      if (!(min >= 1)) return n + 'の直線：最小距離は1以上にしてください。';
      if (max != null && !(max >= min)) return n + 'の直線：最大距離は最小距離以上にしてください。';
      if (!(Number(e.screens) >= 0)) return n + 'の直線：経路上の駒の数が不正です。';
    }
  }
  return null;
}

function symbolConflict(sym, label) {
  if (STANDARD_KINDS.some((k) => k.symbol === sym || k.promoted_symbol === sym)) {
    return label + '「' + sym + '」は一般駒と同じです。別の文字にしてください。';
  }
  for (const c of problemOf().custom_pieces) {
    if (c.id === draft.id) continue;
    const ps = c.promotion && c.promotion.type !== 'none' ? c.promotion.symbol : null;
    if (c.symbol === sym || ps === sym) return label + '「' + sym + '」は特殊駒「' + c.name + '」と同じです。';
  }
  return null;
}

function validateDraft() {
  if (!draft.name.trim()) return '名前を入力してください。';
  if (!draft.symbol.trim()) return '表示文字を入力してください。';
  const c1 = symbolConflict(draft.symbol, '表示文字');
  if (c1) return c1;
  const e1 = validateElems(draft.elems, '通常の動き');
  if (e1) return e1;
  if (draft.promo !== 'none') {
    if (!draft.psymbol.trim()) return '成った後の表示文字を入力してください。';
    if (draft.psymbol === draft.symbol) return '成った後の表示文字は、成る前と別の文字にしてください。';
    const c2 = symbolConflict(draft.psymbol, '成った後の表示文字');
    if (c2) return c2;
    const e2 = validateElems(draft.pelems, '成った後の動き');
    if (e2) return e2;
  }
  const n = Number(draft.count);
  if (!(n >= 0 && n <= 40)) return '総枚数は0～40にしてください。';
  return null;
}

function newId() {
  return 'custom.p' + Date.now().toString(36) + Math.floor(Math.random() * 1296).toString(36);
}

function saveDraft(ev) {
  ev.preventDefault();
  draft.name = $('pd-name').value.trim();
  draft.symbol = $('pd-symbol').value.trim();
  draft.count = $('pd-count').value;
  draft.can_drop = $('pd-drop').checked;
  draft.psymbol = $('pd-psymbol').value.trim();
  const err = validateDraft();
  if (err) { $('pd-error').textContent = err; return; }
  const p = problemOf();
  // 内部識別子は作成時に決め、名前・表示文字を変えても変えない（仕様 第8節）
  if (!draft.id) draft.id = newId();
  const def = fromDraft(draft);
  const i = p.custom_pieces.findIndex((c) => c.id === def.id);
  if (i >= 0) p.custom_pieces[i] = def; else p.custom_pieces.push(def);
  p.custom_inventory[def.id] = Number(draft.count);
  if (!def.can_drop) delete state.attackerHand[def.id];
  // 一般駒の総枚数（減らす指定）を問題へ反映する
  const si = {};
  for (const [id, max] of Object.entries(STANDARD_INVENTORY)) {
    const v = Math.max(0, Math.min(max, Math.floor(Number(draft.std[id]))));
    if (v < max) si[id] = v;
    if ((state.attackerHand[id] || 0) > v) state.attackerHand[id] = v;
  }
  if (Object.keys(si).length) p.standard_inventory = si; else delete p.standard_inventory;
  if ($('pd-library').checked) saveToLibrary(def);
  $('piece-dialog').close();
  refreshKinds();
  state.selected = def.id;
  renderPalette();
  onEdited();
}

// ---------- 登録一覧（このブラウザ内に保存） ----------
function loadLibrary() {
  try {
    const v = JSON.parse(localStorage.getItem(LIBRARY_KEY) || '[]');
    return Array.isArray(v) ? v : [];
  } catch (e) {
    return [];
  }
}

function saveToLibrary(def) {
  const lib = loadLibrary().filter((d) => d.id !== def.id);
  lib.push(def);
  try {
    localStorage.setItem(LIBRARY_KEY, JSON.stringify(lib));
  } catch (e) {
    // 保存できない環境（プライベートモード等）では登録一覧を使わない
  }
}

function openLibrary() {
  const lib = loadLibrary();
  $('library-list').innerHTML = lib.map((d, i) =>
    '<div class="ci" data-li="' + i + '"><span class="sym">' + esc(d.symbol) + '</span>' +
    '<span class="nm">' + esc(d.name) + '<small>' + esc(summary(d)) + '</small></span>' +
    '<button class="btn small" data-add>追加</button><button class="btn small danger" data-remove>一覧から削除</button></div>').join('');
  $('library-msg').textContent = '';
  $('library-dialog').showModal();
}

function onLibraryClick(e) {
  const row = e.target.closest('[data-li]');
  if (!row) return;
  const lib = loadLibrary();
  const def = lib[Number(row.dataset.li)];
  if (e.target.closest('[data-remove]')) {
    lib.splice(Number(row.dataset.li), 1);
    try { localStorage.setItem(LIBRARY_KEY, JSON.stringify(lib)); } catch (err) { /* 無視 */ }
    openLibrary();
    return;
  }
  if (!e.target.closest('[data-add]')) return;
  const p = problemOf();
  const same = p.custom_pieces.find((c) => c.id === def.id);
  if (same && JSON.stringify(same) === JSON.stringify(def)) {
    $('library-msg').textContent = '「' + def.name + '」はこの問題に追加済みです。';
    return;
  }
  // 同じ識別子で能力が違う駒が問題にある場合は、別の駒として追加する
  const copy = JSON.parse(JSON.stringify(def));
  if (same) { copy.id = newId(); copy.captured_as = copy.id; }
  if (p.custom_pieces.some((c) => c.symbol === copy.symbol)) {
    $('library-msg').textContent = '表示文字「' + copy.symbol + '」の特殊駒が既にあります。追加を取りやめました（登録一覧側で表示文字を変えてから追加してください）。';
    return;
  }
  p.custom_pieces.push(copy);
  p.custom_inventory[copy.id] = 2;
  $('library-dialog').close();
  refreshKinds();
  renderPalette();
  onEdited();
}

// ---------- 初期化 ----------
(function bindCustom() {
  $('new-custom').addEventListener('click', () => openEditor(null));
  $('from-library').addEventListener('click', openLibrary);
  $('custom-list').addEventListener('click', onCustomListClick);
  $('custom-list').addEventListener('change', onCustomListChange);
  $('std-inv').addEventListener('change', onStdInvChange);
  for (const c of ['pd-elems', 'pd-pelems']) {
    $(c).addEventListener('click', onElemsClick);
    $(c).addEventListener('input', onElemsInput);
    $(c).addEventListener('change', onElemsInput);
  }
  const addLeap = (list) => () => { listOf(list).push({ type: 'leap', purpose: 'both', offsets: new Set(['0,1']) }); renderElems(); };
  const addRay = (list) => () => { listOf(list).push({ type: 'ray', purpose: 'both', dirs: new Set(['0,1']), min: 1, max: '', screens: 0 }); renderElems(); };
  $('pd-add-leap').addEventListener('click', addLeap('base'));
  $('pd-add-ray').addEventListener('click', addRay('base'));
  $('pd-padd-leap').addEventListener('click', addLeap('promo'));
  $('pd-padd-ray').addEventListener('click', addRay('promo'));
  document.querySelectorAll('[data-preset]').forEach((b) =>
    b.addEventListener('click', () => applyPreset(b.dataset.preset, false)));
  // 名前・表示文字などの入力は編集用の値にも保持する（ひな形や再描画で消えないように）
  $('pd-name').addEventListener('input', () => { draft.name = $('pd-name').value; });
  $('pd-symbol').addEventListener('input', () => { draft.symbol = $('pd-symbol').value; renderElems(); });
  $('pd-psymbol').addEventListener('input', () => { draft.psymbol = $('pd-psymbol').value; renderElems(); });
  $('pd-count').addEventListener('input', () => { draft.count = $('pd-count').value; });
  $('pd-drop').addEventListener('change', () => { draft.can_drop = $('pd-drop').checked; });
  document.querySelectorAll('input[name=pd-promo]').forEach((r) => r.addEventListener('change', () => {
    draft.promo = r.value;
    if (draft.promo !== 'none' && !draft.pelems.length) {
      // 初期値：一般駒の成りに近い「金の動き」
      draft.pelems = [{ type: 'leap', purpose: 'both', offsets: new Set(['0,1', '1,1', '-1,1', '1,0', '-1,0', '0,-1']) }];
    }
    renderPromoBox();
    renderElems();
  }));
  document.querySelectorAll('input[name=pd-view]').forEach((r) => r.addEventListener('change', renderPreview));
  $('pd-std').addEventListener('change', (e) => {
    const t = e.target.closest('[data-dstd]');
    if (!t) return;
    const max = STANDARD_INVENTORY[t.dataset.dstd];
    draft.std[t.dataset.dstd] = Math.max(0, Math.min(max, Math.floor(Number(t.value) || 0)));
    renderDraftStd();
  });
  $('piece-form').addEventListener('submit', saveDraft);
  $('pd-cancel').addEventListener('click', () => $('piece-dialog').close());
  $('library-list').addEventListener('click', onLibraryClick);
  $('library-close').addEventListener('click', () => $('library-dialog').close());
  renderCustomList();
})();
