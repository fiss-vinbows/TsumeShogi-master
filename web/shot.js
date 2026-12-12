// 盤面の画像（スクリーンショット）：表示中の局面（手順の再生中はその手の局面）を PNG に描いて保存・コピーする。
// 画面の要素をそのまま写すのではなく、盤・駒・持駒・題名を canvas に描き直す（どのブラウザでも同じ見た目になるように）。
'use strict';

const SHOT = {
  cell: 56,          // 1マスの大きさ（px）
  margin: 28,        // 盤の外側の余白（筋・段の数字を置く）
  pad: 20,           // 画像の外周の余白
  lineH: 30,         // 持駒・題名の行の高さ
  bg: '#ffffff',
  board: '#e8c27a',
  line: '#5a4320',
  text: '#1f1a14',
  promoted: '#b3261e',
  last: 'rgba(47, 111, 214, 0.25)',
  font: '"Hiragino Mincho ProN", "Yu Mincho", "YuMincho", "MS Mincho", serif',
  uiFont: '"Hiragino Sans", "Yu Gothic UI", "Meiryo", sans-serif',
};

// 画像に描く内容（盤・持駒・題名・何手目か）を集める
function shotContent() {
  const v = currentView();
  let defender;
  let attacker;
  if (v.hands) {
    defender = handText(v.hands.defender);
    attacker = handText(v.hands.attacker);
  } else {
    defender = state.inputOk ? handText(state.defenderHand) : '—';
    attacker = handText(state.attackerHand);
  }
  const title = $('title').textContent.trim();
  let caption = '';
  if (state.view) {
    const ply = state.view.ply;
    caption = ply === 0 ? '初形' : ply + '手目';
  }
  return { board: v.board, last: v.last, defender, attacker, title, caption };
}

// 文字が枠の幅に収まるよう、フォントの大きさを縮める
function fitFont(ctx, text, size, maxWidth, family, weight) {
  let s = size;
  ctx.font = (weight || '') + ' ' + s + 'px ' + family;
  while (s > 8 && ctx.measureText(text).width > maxWidth) {
    s -= 1;
    ctx.font = (weight || '') + ' ' + s + 'px ' + family;
  }
  return s;
}

function drawBoardImage() {
  const c = shotContent();
  const S = SHOT;
  const boardPx = S.cell * 9;
  const headH = (c.title || c.caption) ? S.lineH + 6 : 0;
  const width = S.pad * 2 + boardPx + S.margin;
  const height = S.pad * 2 + headH + S.lineH + S.margin + boardPx + 8 + S.lineH;
  const scale = 2; // 高解像度で描く
  const cv = document.createElement('canvas');
  cv.width = width * scale;
  cv.height = height * scale;
  const ctx = cv.getContext('2d');
  ctx.scale(scale, scale);
  ctx.fillStyle = S.bg;
  ctx.fillRect(0, 0, width, height);
  ctx.textBaseline = 'middle';

  let y = S.pad;
  const x0 = S.pad;
  // 題名・何手目か
  if (headH) {
    ctx.fillStyle = S.text;
    ctx.textAlign = 'left';
    const head = [c.title, c.caption].filter((s) => s).join('　');
    fitFont(ctx, head, 18, boardPx + S.margin, S.uiFont, 'bold');
    ctx.fillText(head, x0, y + S.lineH / 2);
    y += headH;
  }
  // 玉方の持駒
  ctx.textAlign = 'left';
  ctx.fillStyle = S.text;
  const dText = '△玉方の持駒：' + c.defender;
  fitFont(ctx, dText, 16, boardPx + S.margin, S.uiFont);
  ctx.fillText(dText, x0, y + S.lineH / 2);
  y += S.lineH;

  // 筋の数字（盤の上）
  const bx = x0;
  const by = y + S.margin;
  ctx.font = '14px ' + S.uiFont;
  ctx.textAlign = 'center';
  ctx.fillStyle = S.text;
  for (let f = 9; f >= 1; f--) {
    ctx.fillText(String(f), bx + (9 - f) * S.cell + S.cell / 2, y + S.margin / 2);
  }
  // 段の漢数字（盤の右）
  for (let r = 1; r <= 9; r++) {
    ctx.fillText(RANK_KANJI[r - 1], bx + boardPx + S.margin / 2, by + (r - 1) * S.cell + S.cell / 2);
  }

  // 盤
  ctx.fillStyle = S.board;
  ctx.fillRect(bx, by, boardPx, boardPx);
  if (c.last) {
    ctx.fillStyle = S.last;
    ctx.fillRect(bx + (9 - c.last[0]) * S.cell, by + (c.last[1] - 1) * S.cell, S.cell, S.cell);
  }
  ctx.strokeStyle = S.line;
  ctx.lineWidth = 1;
  for (let i = 0; i <= 9; i++) {
    ctx.beginPath();
    ctx.moveTo(bx + i * S.cell + 0.5, by);
    ctx.lineTo(bx + i * S.cell + 0.5, by + boardPx);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(bx, by + i * S.cell + 0.5);
    ctx.lineTo(bx + boardPx, by + i * S.cell + 0.5);
    ctx.stroke();
  }
  ctx.lineWidth = 2;
  ctx.strokeRect(bx, by, boardPx, boardPx);
  // 星（3・6筋 × 3・6段の交点）
  ctx.fillStyle = S.line;
  for (const fx of [3, 6]) {
    for (const ry of [3, 6]) {
      ctx.beginPath();
      ctx.arc(bx + fx * S.cell, by + ry * S.cell, 3, 0, Math.PI * 2);
      ctx.fill();
    }
  }

  // 駒
  for (let r = 1; r <= 9; r++) {
    for (let f = 9; f >= 1; f--) {
      const p = c.board.get(f + ',' + r);
      if (!p) continue;
      const sym = symbolOf(p.piece, p.promoted);
      const cx = bx + (9 - f) * S.cell + S.cell / 2;
      const cy = by + (r - 1) * S.cell + S.cell / 2;
      ctx.save();
      ctx.translate(cx, cy);
      if (p.side === 'defender') ctx.rotate(Math.PI);
      ctx.fillStyle = p.promoted ? S.promoted : S.text;
      ctx.textAlign = 'center';
      fitFont(ctx, sym, Math.round(S.cell * 0.66), S.cell - 6, S.font, 'bold');
      ctx.fillText(sym, 0, 1);
      ctx.restore();
    }
  }
  y = by + boardPx + 8;

  // 攻め方の持駒
  ctx.textAlign = 'left';
  ctx.fillStyle = S.text;
  const aText = '▲攻め方の持駒：' + c.attacker;
  fitFont(ctx, aText, 16, boardPx + S.margin, S.uiFont);
  ctx.fillText(aText, x0, y + S.lineH / 2);
  return cv;
}

// 保存するファイル名（題名＋何手目か。使えない文字は _ に置き換える）
function shotFileName() {
  const c = shotContent();
  const base = (c.title.replace(/^「|」.*$/g, '') || '詰将棋') + (c.caption ? '_' + c.caption : '');
  return base.replace(/[\\/:*?"<>|\s]/g, '_').slice(0, 60) + '.png';
}

function shotStatus(text, ok) {
  const el = $('shot-status');
  el.textContent = text;
  el.className = 'shot-status' + (ok === false ? ' ng' : '');
  clearTimeout(shotStatus.timer);
  shotStatus.timer = setTimeout(() => { el.textContent = ''; }, 4000);
}

function saveBoardImage() {
  drawBoardImage().toBlob(async (blob) => {
    if (!blob) { shotStatus('画像を作れませんでした', false); return; }
    try {
      const r = await saveBlob(shotFileName(), blob);  // app.js（デスクトップ版は保存先を選ぶ画面）
      if (r === null) shotStatus('保存を取り消しました');
      else shotStatus(r === 'download' ? '画像を保存しました' : '画像を保存しました：' + r);
    } catch (e) {
      shotStatus('画像を保存できませんでした：' + (e && e.message ? e.message : e), false);
    }
  }, 'image/png');
}

function copyBoardImage() {
  if (!navigator.clipboard || typeof ClipboardItem === 'undefined') {
    shotStatus('このブラウザでは画像のコピーができません。「画像を保存」を使ってください', false);
    return;
  }
  // Safari はクリックの直後に write を呼ぶ必要があるため、Promise のまま渡す
  const blobP = new Promise((res, rej) => drawBoardImage().toBlob((b) => (b ? res(b) : rej(new Error('画像を作れませんでした'))), 'image/png'));
  navigator.clipboard.write([new ClipboardItem({ 'image/png': blobP })])
    .then(() => shotStatus('画像をコピーしました（貼り付けて使えます）'))
    .catch((e) => shotStatus('コピーできませんでした：' + (e && e.message ? e.message : e), false));
}

$('shot-save').addEventListener('click', saveBoardImage);
$('shot-copy').addEventListener('click', copyBoardImage);
