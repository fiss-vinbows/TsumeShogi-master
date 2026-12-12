// 盤面の編集操作（マウス・タッチ共通の Pointer イベント）。
// - 空きマス：左ボタンを押すと周囲8方向に駒の候補を表示し、方向へドラッグして離すと配置する
// - 駒のあるマス：クリックで状態を切り替え、ドラッグで移動する
// 先手＝攻め方、後手＝玉方。作意の入力中・解答の再生中・探索中は編集しない。
'use strict';

// 8方向の候補（クイックチェンジ）。並びは利用者が設定でき、このブラウザに保存する。
// 空きマスで左ボタンなら先手（攻め方）、右ボタンなら後手（玉方）の駒を置く。
// 位置は3×3の格子の順（左上・上・右上・左・右・左下・下・右下）。'custom' は特殊駒枠。
const RADIAL_POS = [
  { dx: -1, dy: -1 }, { dx: 0, dy: -1 }, { dx: 1, dy: -1 },
  { dx: -1, dy: 0 }, { dx: 1, dy: 0 },
  { dx: -1, dy: 1 }, { dx: 0, dy: 1 }, { dx: 1, dy: 1 },
];
const RADIAL_DEFAULT = ['custom', 'rook', 'bishop', 'pawn', 'gold', 'lance', 'knight', 'silver'];
const RADIAL_KEY = 'tsume.radialLayout.v1';
const RADIAL_LABEL = { rook: '飛', bishop: '角', gold: '金', silver: '銀', knight: '桂', lance: '香', pawn: '歩', custom: '特殊駒枠' };

function loadRadialLayout() {
  try {
    const v = JSON.parse(localStorage.getItem(RADIAL_KEY) || 'null');
    // 7種類の一般駒と特殊駒枠がちょうど1つずつあるときだけ使う
    if (Array.isArray(v) && v.length === 8 && [...v].sort().join() === [...RADIAL_DEFAULT].sort().join()) return v;
  } catch (e) {
    // 保存できない環境では初期の並びを使う
  }
  return RADIAL_DEFAULT.slice();
}

let radialLayout = loadRadialLayout();

function saveRadialLayout() {
  try {
    localStorage.setItem(RADIAL_KEY, JSON.stringify(radialLayout));
  } catch (e) {
    // 保存できなくても、この画面を開いている間は設定が有効
  }
}

// 特殊駒枠に入る駒（なければ null）
function customSlotPiece() {
  const cus = customPieces().map((c) => c.id);
  if (!cus.length) return null;
  return cus.includes(state.selected) ? state.selected : cus[0];
}

// 8方向それぞれに置く駒（不成）。特殊駒枠が空なら null。
function radialSpecs(side) {
  return radialLayout.map((t) => {
    const piece = t === 'custom' ? customSlotPiece() : t;
    return piece ? { side, piece, promoted: false, slot: t } : null;
  });
}

function renderRadialConfig() {
  const box = $('radial-config');
  if (!box) return;
  const opts = (cur) => RADIAL_DEFAULT.slice().sort((x, y) => (x === 'custom') - (y === 'custom'))
    .map((t) => '<option value="' + t + '"' + (t === cur ? ' selected' : '') + '>' + RADIAL_LABEL[t] + '</option>').join('');
  const cells = [];
  let i = 0;
  for (let k = 0; k < 9; k++) {
    if (k === 4) {
      cells.push('<div class="rc-center">空きマス</div>');
      continue;
    }
    const t = radialLayout[i];
    const slot = t === 'custom' ? customSlotPiece() : null;
    const extra = t === 'custom' ? '<small>' + (slot ? esc(symbolOf(slot, false)) + ' ' + esc(kindInfo(slot).name || '') : 'なし') + '</small>' : '';
    cells.push('<div class="rc-cell"><select data-slot="' + i + '" aria-label="配置の候補">' + opts(t) + '</select>' + extra + '</div>');
    i++;
  }
  box.innerHTML = cells.join('');
}

function onRadialConfigChange(e) {
  const sel = e.target.closest('select[data-slot]');
  if (!sel) return;
  const i = Number(sel.dataset.slot);
  const want = sel.value;
  const j = radialLayout.indexOf(want);
  // 選んだ駒があった方向と入れ替える
  if (j >= 0 && j !== i) radialLayout[j] = radialLayout[i];
  radialLayout[i] = want;
  saveRadialLayout();
  renderRadialConfig();
}

const DRAG_START_PX = 6;

let gesture = null; // 押している間の操作の状態
// 右ボタンで候補を出した操作の直後に届く contextmenu（右クリックによる削除）を1回無視する。
// Windows ではボタンを離した後、macOS では押した直後に届くため、押した時点で印を付ける。
state.suppressContextMenu = false;

function editBlocked() {
  return !!(state.view || state.solving || state.sakuiInput);
}

function cellAt(x, y) {
  const el = document.elementFromPoint(x, y);
  return el ? el.closest('#board .cell') : null;
}

function keyOf(cell) {
  return cell.dataset.f + ',' + cell.dataset.r;
}

// クリックによる状態の切り替え
function cycledPiece(p) {
  if (p.piece === 'king') return null; // 玉は別処理
  if (!kindInfo(p.piece).can_promote) {
    return { side: p.side === 'attacker' ? 'defender' : 'attacker', piece: p.piece, promoted: false };
  }
  // 先手の不成 → 先手の成 → 後手の不成 → 後手の成 → 先手の不成
  if (!p.promoted) return { side: p.side, piece: p.piece, promoted: true };
  return { side: p.side === 'attacker' ? 'defender' : 'attacker', piece: p.piece, promoted: false };
}

function clickPiece(key) {
  const p = state.board.get(key);
  if (!p) return;
  if (p.piece === 'king') {
    const other = [...state.board].find(([k, v]) => k !== key && v.piece === 'king');
    if (!other) {
      setKingHint('玉方の玉は必ず必要なため、先後を切り替えられません（双玉のときは2枚の先後を入れ替えます）。');
      return;
    }
    // 双玉：2枚の玉の先後を入れ替える
    state.board.set(key, { side: other[1].side, piece: 'king', promoted: false });
    state.board.set(other[0], { side: p.side, piece: 'king', promoted: false });
    setKingHint('');
    onEdited();
    return;
  }
  state.board.set(key, cycledPiece(p));
  setKingHint('');
  onEdited();
}

// ---------- 8方向の候補 ----------
function showRadial(cell, side) {
  const rect = cell.getBoundingClientRect();
  const size = rect.width;
  const box = document.createElement('div');
  box.className = 'radial';
  box.style.left = rect.left + 'px';
  box.style.top = rect.top + 'px';
  box.style.setProperty('--cell', size + 'px');
  const specs = radialSpecs(side);
  box.classList.toggle('defender-side', side === 'defender');
  box.innerHTML = '<div class="radial-center"></div>' + RADIAL_POS.map((d, i) => {
    const spec = specs[i];
    const cls = 'radial-item' + (radialLayout[i] === 'custom' ? ' selected-slot' : '') + (spec ? '' : ' empty') +
      (side === 'defender' ? ' defender' : '');
    const inner = spec
      ? '<span class="pc">' + esc(symbolOf(spec.piece, false)) + '</span><small>' + esc(kindInfo(spec.piece).name || '') + '</small>'
      : '<small>特殊駒なし</small>';
    return '<div class="' + cls + '" data-i="' + i + '" style="left:' + (d.dx * size) + 'px;top:' + (d.dy * size) + 'px">' + inner + '</div>';
  }).join('');
  document.body.appendChild(box);
  return { box, cx: rect.left + size / 2, cy: rect.top + size / 2, size, specs };
}

function radialIndex(g, x, y) {
  const vx = x - g.radial.cx;
  const vy = y - g.radial.cy;
  if (Math.hypot(vx, vy) < g.radial.size * 0.4) return -1;
  // 画面の角度から8方向のどれかを選ぶ
  const a = Math.atan2(vy, vx); // 右が0、下が正
  const sector = ((Math.round(a / (Math.PI / 4)) % 8) + 8) % 8; // 0:右 1:右下 2:下 3:左下 4:左 5:左上 6:上 7:右上
  // 角度の区分 → 3×3格子の位置
  const map = { 0: 4, 1: 7, 2: 6, 3: 5, 4: 3, 5: 0, 6: 1, 7: 2 };
  return map[sector];
}

function highlightRadial(g, idx) {
  g.radial.box.querySelectorAll('.radial-item').forEach((el) => {
    el.classList.toggle('active', Number(el.dataset.i) === idx);
  });
}

// ---------- ドラッグ中の駒の表示 ----------
function showGhost(p, x, y, size) {
  const el = document.createElement('div');
  el.className = 'drag-ghost' + (p.side === 'defender' ? ' defender' : '') + (p.promoted ? ' promoted' : '');
  el.style.setProperty('--cell', size + 'px');
  el.innerHTML = '<span class="pc">' + esc(symbolOf(p.piece, p.promoted)) + '</span>';
  document.body.appendChild(el);
  moveGhost(el, x, y);
  return el;
}

function moveGhost(el, x, y) {
  el.style.left = x + 'px';
  el.style.top = y + 'px';
}

function clearDropTarget() {
  document.querySelectorAll('#board .cell.drop-target').forEach((c) => c.classList.remove('drop-target'));
}

// ---------- Pointer イベント ----------
function onPointerDown(e) {
  if ((e.button !== 0 && e.button !== 2) || editBlocked()) return;
  const cell = e.target.closest('#board .cell');
  if (!cell) return;
  const key = keyOf(cell);
  const cur = state.board.get(key);
  // 右ボタン：空きマスなら後手の駒の候補を出す。駒のあるマスは右クリックでの削除（app.js）に任せる
  if (e.button === 2) {
    if (cur || state.placingAttackerKing) return;
    e.preventDefault();
    state.suppressContextMenu = true;
    try { $('board').setPointerCapture(e.pointerId); } catch (err) { /* 捕捉できない環境でも続ける */ }
    gesture = { type: 'radial', key, radial: showRadial(cell, 'defender'), idx: -1, right: true };
    return;
  }
  e.preventDefault();
  // 双玉：攻め方の玉を置くマスの選択中
  if (state.placingAttackerKing) {
    if (cur && cur.piece === 'king') { setKingHint('玉のあるマスには置けません。別のマスを選んでください。'); return; }
    state.board.set(key, { side: 'attacker', piece: 'king', promoted: false });
    state.placingAttackerKing = false;
    setKingHint('');
    onEdited();
    return;
  }
  try { $('board').setPointerCapture(e.pointerId); } catch (err) { /* 捕捉できない環境でも操作は続ける */ }
  if (cur) {
    gesture = { type: 'piece', key, piece: cur, x0: e.clientX, y0: e.clientY, dragging: false, size: cell.getBoundingClientRect().width };
  } else {
    gesture = { type: 'radial', key, radial: showRadial(cell, 'attacker'), idx: -1 };
  }
}

function onPointerMove(e) {
  const g = gesture;
  if (!g) return;
  if (g.type === 'radial') {
    const idx = radialIndex(g, e.clientX, e.clientY);
    if (idx !== g.idx) {
      g.idx = idx;
      highlightRadial(g, idx);
    }
    return;
  }
  if (!g.dragging && Math.hypot(e.clientX - g.x0, e.clientY - g.y0) >= DRAG_START_PX) {
    g.dragging = true;
    g.ghost = showGhost(g.piece, e.clientX, e.clientY, g.size);
    const from = document.querySelector('#board .cell[data-f="' + g.key.split(',')[0] + '"][data-r="' + g.key.split(',')[1] + '"]');
    if (from) from.classList.add('drag-from');
  }
  if (g.dragging) {
    moveGhost(g.ghost, e.clientX, e.clientY);
    clearDropTarget();
    const c = cellAt(e.clientX, e.clientY);
    if (c) c.classList.add('drop-target');
  }
}

function onPointerUp(e) {
  const g = gesture;
  if (!g) return;
  gesture = null;
  if (g.type === 'radial') {
    g.radial.box.remove();
    if (g.right) {
      // contextmenu が届かない環境に備え、少し後に印を外す
      setTimeout(() => { state.suppressContextMenu = false; }, 400);
    }
    const idx = radialIndex(g, e.clientX, e.clientY);
    if (idx < 0) return; // 中央で離した：取りやめ
    const spec = g.radial.specs[idx];
    if (!spec) return; // 特殊駒枠が空
    state.board.set(g.key, { side: spec.side, piece: spec.piece, promoted: false });
    setKingHint('');
    onEdited();
    return;
  }
  if (!g.dragging) {
    clickPiece(g.key);
    return;
  }
  // ドラッグで移動
  g.ghost.remove();
  clearDropTarget();
  const target = cellAt(e.clientX, e.clientY);
  if (!target) { renderBoard(); return; } // 盤の外：取りやめ
  const to = keyOf(target);
  if (to === g.key) { renderBoard(); return; }
  const dst = state.board.get(to);
  if (dst && dst.piece === 'king') {
    setKingHint('玉のあるマスへは移動できません。');
    renderBoard();
    return;
  }
  state.board.delete(g.key);
  state.board.set(to, g.piece); // 種類・向き・成りはそのまま
  setKingHint('');
  onEdited();
}

function onPointerCancel() {
  const g = gesture;
  gesture = null;
  if (!g) return;
  if (g.type === 'radial') g.radial.box.remove();
  if (g.ghost) g.ghost.remove();
  clearDropTarget();
  renderBoard();
}

(function bindBoardEdit() {
  const b = $('board');
  b.addEventListener('pointerdown', onPointerDown);
  b.addEventListener('pointermove', onPointerMove);
  b.addEventListener('pointerup', onPointerUp);
  b.addEventListener('pointercancel', onPointerCancel);
  b.addEventListener('dragstart', (e) => e.preventDefault());
  $('radial-config').addEventListener('change', onRadialConfigChange);
  $('radial-reset').addEventListener('click', () => {
    radialLayout = RADIAL_DEFAULT.slice();
    saveRadialLayout();
    renderRadialConfig();
  });
  renderRadialConfig();
})();
