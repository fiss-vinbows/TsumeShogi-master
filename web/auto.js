// 盤面編集に追従するリアルタイム詰み検証（仕様 第14節、段階8）。
// - 「編集しながら詰み検証」のオン／オフ（初期はオフ）と一時停止・再開。
// - 編集が確定し入力検査が通ったら、少し待って現在の問題だけを別の Worker で探索する。
//   編集が入ったら探索中の Worker をすぐ止め、以前の結果は表示しない（変更番号で古い結果を捨てる）。
// - 範囲は詰みの有無と手順の発見まで（最短・最長は未確認と明示。余詰・変同などは作品検証で行う）。
// - 無駄合いを除く規則（既定）では、詰みの確認と同時に手数の検証（基準 v2）を別の Worker で動かし、
//   その候補（この手数以内に詰む手順）を表示手順にする。探索の手順は無駄合い込みなので表示しない。
//   手順が99手を超える問題（手数の検証の上限）や時間内に候補が出ない場合だけ、無駄合い込みの手順を明示して表示する。
// - 手動の探索・手数の検証・作品検証の実行中は自動検証を一時停止し、終わったら再開する。
// - 入力中の盤面を解答の盤面に自動で置き換えない（「結果の手順を表示」で見る）。
'use strict';

const AUTO_DELAY_MS = 400;   // 編集の確定から探索開始までの待ち時間
const AUTO_SECONDS = 30;     // 自動検証の探索の時間上限（試作の実測で決める。報告問題はブラウザで約13秒）
const AUTO_MEMORY_MIB = 128; // 自動検証の局面表の上限

// worker：詰みの確認、lworker：手数の検証（無駄合いを除く規則のときだけ）
// result：詰みの確認の結果、cand：手数の検証の最新の候補、len：手数の検証の結果、done：この配置の検証が終わった
state.auto = { on: false, paused: false, rev: 0, worker: null, lworker: null, timer: null, tick: null,
  result: null, cand: null, len: null, done: false, resultRev: -1, started: 0 };

function autoSetStatus(text, cls) {
  const el = $('auto-status');
  el.textContent = text;
  el.className = 'check-status' + (cls ? ' ' + cls : '');
  $('auto-show').hidden = !autoLine();
}

// 表示できる手順（現在の配置の結果だけ）。無駄合いを除く規則では手数の検証の手順を優先する。
function autoLine() {
  const a = state.auto;
  const r = a.result;
  if (a.resultRev !== a.rev || !r || !r.ok || r.status !== 'mate') return null;
  const lenOk = a.len && a.len.ok && a.len.plies != null && !a.len.check_failed;
  if (lenOk) {
    return { main_line: a.len.main_line, main_line_text: a.len.main_line_text, plies: a.len.plies,
      end_hand_text: a.len.end_hand_text, alternatives: [], verified: !!a.len.check_ok,
      label: '編集しながら詰み検証の手順（' + a.len.rule + '）',
      note: a.len.plies + '手詰（' + (a.len.check_ok ? '独立した検査済み' : '独立した検査は未完了') + '）' };
  }
  if (a.cand) {
    return { main_line: a.cand.main_line, main_line_text: a.cand.main_line_text, plies: a.cand.plies,
      end_hand_text: a.cand.end_hand_text || '', alternatives: [], verified: false,
      label: '編集しながら詰み検証の手順（無駄合い除外・基準 v2）',
      note: a.cand.plies + '手以内に詰むことは確認済み。最短・最長は未確認' };
  }
  // 無駄合い込みの手順は、無駄合い込みの規則か、無駄合いを除いた手順が得られなかったときだけ表示する
  if (autoMudaaiExclude() && !(a.done || r.main_line.length > 99)) return null;
  return { main_line: r.main_line, main_line_text: r.main_line_text, plies: r.plies,
    end_hand_text: r.end_hand_text, alternatives: [], verified: false,
    label: '編集しながら詰み検証の手順（無駄合い込み）',
    note: '無駄合い込み・最短／最長は未確認。駒余り（表示手順）：' + r.end_hand_text };
}

function autoMudaaiExclude() {
  return typeof currentMudaaiRule !== 'function' || currentMudaaiRule() === 'exclude';
}

// 現在の配置の結果から状態の表示を作る
function autoRender() {
  const a = state.auto;
  const r = a.result;
  const sec = ((performance.now() - a.started) / 1000).toFixed(0);
  if (!r) {
    if (a.cand) {
      // 詰みの確認より先に手数の検証の候補が出た（候補の手順は詰む手順なので詰みは確定）
      autoSetStatus('探索中… ' + sec + ' 秒　候補：' + a.cand.plies + '手以内に詰み（無駄合い除外・基準 v2）');
    } else {
      autoSetStatus('探索中… ' + sec + ' 秒');
    }
    return;
  }
  if (!r.ok) { autoSetStatus('入力未完了／入力エラー：' + r.error, 'ng'); return; }
  if (r.status === 'no_mate') { autoSetStatus('不詰確認　' + r.elapsed_seconds.toFixed(1) + ' 秒', 'ok'); return; }
  if (r.status !== 'mate') { autoSetStatus('未解決：' + r.reason + '（不詰とは断定していません）', 'ng'); return; }
  const head = '詰み確認（' + r.elapsed_seconds.toFixed(1) + ' 秒）：';
  if (!autoMudaaiExclude()) {
    autoSetStatus(head + '表示手順 ' + r.plies + '手（無駄合い込み・最短／最長は未確認）　駒余り（表示手順）：' +
      r.end_hand_text, 'ok');
    return;
  }
  const L = a.len;
  if (L && L.ok && L.plies != null && L.check_failed) {
    // 手数の検証が独立した検査と矛盾した：確定として表示しない
    autoSetStatus(head + '手数の検証できません：' + L.check_text + '（探索の結果は ' + L.plies + '手）', 'ng');
    return;
  }
  if (L && L.ok && L.plies != null) {
    autoSetStatus(head + L.plies + '手詰（' + L.rule + '、' +
      (L.check_ok ? '独立した検査済み' : '独立した検査は未完了') + '）' +
      (L.ends_with_mudaai ? '　以下無駄合い' : '') + '　駒余り：' + L.end_hand_text, 'ok');
    return;
  }
  if (a.cand) {
    autoSetStatus(head + '表示手順 ' + a.cand.plies + '手（無駄合い除外・基準 v2。' + a.cand.plies + '手以内に詰むことは確認済み・' +
      (a.done ? '最短／最長は未確認' : '最短を確認中… ' + sec + ' 秒') + '）　駒余り（表示手順）：' + (a.cand.end_hand_text || ''), 'ok');
    return;
  }
  if (r.main_line.length > 99) {
    autoSetStatus(head + '表示手順 ' + r.plies + '手（手順が99手を超えるため無駄合い込み・最短／最長は未確認）　駒余り（表示手順）：' +
      r.end_hand_text, 'ok');
    return;
  }
  if (!a.done) {
    autoSetStatus(head + '無駄合いを除いた手順を探索中… ' + sec + ' 秒', 'ok');
    return;
  }
  const why = L && !L.ok ? L.error : (L && L.reason) || '時間内に見つからず';
  autoSetStatus(head + '無駄合いを除いた手順は未確認（' + why + '）。表示手順は無駄合い込み ' + r.plies + '手', 'ok');
}

function autoStop() {
  if (state.auto.worker) { state.auto.worker.terminate(); state.auto.worker = null; }
  if (state.auto.lworker) { state.auto.lworker.terminate(); state.auto.lworker = null; }
  clearTimeout(state.auto.timer);
  state.auto.timer = null;
  clearInterval(state.auto.tick);
  state.auto.tick = null;
}

// 手動の探索・検証が動いているか（動いていれば自動検証は待つ）
function autoBusy() {
  return state.solving || (typeof verifyWorker !== 'undefined' && verifyWorker) || (typeof workWorker !== 'undefined' && workWorker);
}

// 盤面などを編集したとき（入力検査の前）：古い探索を止め、以前の結果を捨てる
function autoOnEdited() {
  state.auto.rev++;
  autoStop();
  autoClear();
  if (state.auto.on && !state.auto.paused) autoSetStatus('入力中…（入力検査待ち）');
}

function autoClear() {
  state.auto.result = null;
  state.auto.cand = null;
  state.auto.len = null;
  state.auto.done = false;
}

// 入力検査が終わったとき
function autoOnChecked(ok, error) {
  if (!state.auto.on) return;
  if (state.auto.paused) { autoSetStatus('一時停止'); return; }
  if (!ok) { autoSetStatus('入力未完了／入力エラー：' + error, 'ng'); return; }
  if (state.auto.resultRev === state.auto.rev && state.auto.done) return; // この配置は検証済み
  const rev = state.auto.rev;
  autoSetStatus('検証待ち');
  clearTimeout(state.auto.timer);
  state.auto.timer = setTimeout(() => autoStart(rev), AUTO_DELAY_MS);
}

// 両方の Worker が終わったら、この配置の検証を終える
function autoCheckDone(rev) {
  const a = state.auto;
  if (rev !== a.rev) return;
  if (!a.worker && !a.lworker) { a.done = true; clearInterval(a.tick); a.tick = null; }
  autoRender();
}

function autoStart(rev) {
  const a = state.auto;
  if (!a.on || rev !== a.rev) return;
  if (a.paused) { autoSetStatus('一時停止'); return; }
  if (!state.inputOk) return;
  if (autoBusy()) {
    // 手動の探索・検証と競合させない：終わるまで待つ
    autoSetStatus('一時停止（手動の探索・検証の実行中）');
    a.timer = setTimeout(() => autoStart(rev), 1000);
    return;
  }
  autoStop();
  autoClear();
  a.resultRev = rev;
  a.started = performance.now();
  const doc = engineDocument();

  // 詰みの確認（無駄合い込みの探索。証明木・不詰の証拠を検査する）
  const w = new Worker('worker.js' + ASSET_VERSION);
  a.worker = w;
  w.onmessage = (e) => {
    const m = e.data;
    if (rev !== a.rev) return;
    if (m.type === 'progress') return;
    if (m.type !== 'result' && m.type !== 'init_error') return;
    w.terminate();
    if (a.worker === w) a.worker = null;
    a.result = m.type === 'result' ? m.result : { ok: false, error: m.error };
    // 詰まない・未解決・入力エラーなら手数の検証は不要
    if ((!a.result.ok || a.result.status !== 'mate') && a.lworker) { a.lworker.terminate(); a.lworker = null; }
    autoCheckDone(rev);
  };
  w.onerror = (e) => {
    w.terminate();
    if (a.worker === w) a.worker = null;
    if (a.lworker) { a.lworker.terminate(); a.lworker = null; }
    if (rev === a.rev) autoSetStatus('エンジンが異常終了しました：' + (e.message || ''), 'ng');
  };
  w.postMessage({ id: 1, fn: 'solve', arg: { document: doc, limits: { seconds: AUTO_SECONDS, memory_mib: AUTO_MEMORY_MIB } } });

  // 無駄合いを除く規則：手数の検証（基準 v2）を同時に始め、候補の手順を表示手順にする
  if (autoMudaaiExclude()) {
    const lw = new Worker('worker.js' + ASSET_VERSION);
    a.lworker = lw;
    const endLength = (res) => {
      lw.terminate();
      if (a.lworker === lw) a.lworker = null;
      if (rev !== a.rev) return;
      a.len = res;
      autoCheckDone(rev);
    };
    lw.onmessage = (e) => {
      const m = e.data;
      if (rev !== a.rev) return;
      if (m.type === 'candidate') { a.cand = m.data; autoRender(); }
      else if (m.type === 'result') endLength(m.result);
      else if (m.type === 'init_error') endLength({ ok: false, error: m.error });
    };
    lw.onerror = (e) => endLength({ ok: false, error: 'エンジンが異常終了しました：' + (e.message || '') });
    lw.postMessage({ id: 1, fn: 'verify_length', arg: { document: doc, rule: 'exclude', seconds: AUTO_SECONDS } });
  }
  a.tick = setInterval(() => { if (rev === a.rev) autoRender(); }, 1000);
  autoRender();
}

// 手動の探索・検証を始めるとき：動いている自動検証を止める（終わったら autoOnManualDone で最初からやり直す）
function autoPauseForManual() {
  if (!state.auto.on) return;
  autoStop();
  if (!state.auto.done) autoClear();
  if (!state.auto.paused) autoSetStatus('一時停止（手動の探索・検証の実行中）');
}

// 手動の探索・検証が終わったとき：保留中の自動検証を再開する
function autoOnManualDone() {
  if (state.auto.on && !state.auto.paused && state.inputOk && !(state.auto.resultRev === state.auto.rev && state.auto.done)) {
    autoOnChecked(true, '');
  }
}

function autoShow() {
  const line = autoLine();
  if (line) setLine(line, 0);
}

(function bindAuto() {
  $('auto-on').addEventListener('change', (e) => {
    state.auto.on = e.target.checked;
    $('auto-pause').disabled = !state.auto.on;
    if (!state.auto.on) {
      autoStop();
      if (!state.auto.done) autoClear();
      autoSetStatus('オフ');
      return;
    }
    state.auto.paused = false;
    $('auto-pause').textContent = '一時停止';
    autoOnChecked(state.inputOk, $('check-status').textContent);
  });
  $('auto-pause').addEventListener('click', () => {
    state.auto.paused = !state.auto.paused;
    $('auto-pause').textContent = state.auto.paused ? '再開' : '一時停止';
    if (state.auto.paused) {
      autoStop();
      if (!state.auto.done) autoClear();
      autoSetStatus('一時停止');
    } else {
      autoClear();
      autoOnChecked(state.inputOk, $('check-status').textContent);
    }
  });
  $('auto-show').addEventListener('click', autoShow);
})();
