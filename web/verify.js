// 手数の検証（作品検証の一部、仕様 第12節・第13節）。
// 詰みを確認した後に、攻め方最短・玉方最長の手数と手順を、無駄合いを除く／含む基準で確かめる。
// 探索とは別の Worker で実行し、停止できる。結果は採用した基準を明示して表示する。
'use strict';

let verifyWorker = null;
let verifyWorker2 = null; // 品質優先で同時に動かす2つ目（二重カウント対策なし）
let verifyTimer = null;
// 品質優先の Worker 1つあたりのメモリ上限（MiB）
const QUALITY_MEMORY_MIB = 1024;

function renderVerify(r) {
  const box = $('verify-box');
  if (state.verifyAuto && (verifyWorker || state.verified)) {
    // 解くと同時に始めた手数の検証：詰みでなければ止め、詰みならそのまま続ける
    if (r && r.ok && r.status === 'no_mate' && verifyWorker) finishVerify({ ok: true, plies: null, reason: '不詰のため中止' });
    box.hidden = !(r && r.ok && r.status !== 'no_mate') && !state.verified;
    return;
  }
  if (!r || !r.ok || r.status !== 'mate') { box.hidden = true; return; }
  box.hidden = false;
  $('verify-result').textContent = '';
  $('verify-show').hidden = true;
  $('verify-run').disabled = false;
  $('verify-stop').disabled = true;
}

// opts.auto：「解く」から自動で始めた場合（無駄合いを除く規則）。候補・確定の手順を自動で表示する。
// opts.then：検証が終わった（止めた場合を含む）後に1回だけ呼ぶ関数（品質優先の後の詰みの確認）
function runVerify(opts) {
  if (verifyWorker || !state.inputOk) return;
  state.verifyAuto = !!(opts && opts.auto);
  state.verifyThen = (opts && opts.then) || null;
  if (typeof autoPauseForManual === 'function') autoPauseForManual();

  state.verified = null;
  state.verifyCandidate = null;
  // 「解く」から自動で始めた場合も、画面で選んだ返し方（品質優先／確定と検査）と基準（v2／v3）に従う。
  // 問題の規則が無駄合いを除くときに自動で始めるので、「無駄合いを含む」が選ばれていれば基準 v2 にする。
  // 手数の検証の欄は画面に出さないので、「解く」からは常に品質優先・無駄合いを除く（基準 v3）にする（2026-12-05）
  if (state.verifyAuto) { $('verify-mode').value = 'quality'; $('verify-rule').value = 'exclude3'; }
  const rule = $('verify-rule').value;
  const quality = $('verify-mode').value === 'quality';
  const seconds = Math.max(5, Number($('verify-seconds').value) || 300);
  const started = performance.now();
  $('verify-run').disabled = true;
  $('verify-stop').disabled = false;
  $('verify-show').hidden = true;
  $('verify-candidate').hidden = true;
  $('verify-show-candidate').hidden = true;
  state.verifyCandidate = null;
  $('verify-result').textContent = '検証中…';
  verifyTimer = setInterval(() => {
    $('verify-result').textContent = '検証中… ' + ((performance.now() - started) / 1000).toFixed(0) + ' 秒';
  }, 1000);
  if (quality) {
    // 品質優先：二重カウント対策あり・なしの2つの Worker で同時に解き、先に手順を返した方を使う
    // （片方の設定では詰みを見つけられない問題があるため。USI 版の ReturnMode=Quality と同じ考え方）
    let pending = 2;
    let lastFail = null;
    const doc = engineDocument();
    const make = (dc) => {
      const w = new Worker('worker.js' + ASSET_VERSION);
      w.onmessage = (e) => {
        const m = e.data;
        if (m.type === 'candidate') { if (!state.verifyCandidate) showCandidate(m.data); return; }
        if (m.type === 'init_error') { finishVerify({ ok: false, error: m.error }); return; }
        if (m.type !== 'result') return;
        if (m.result.ok && m.result.plies != null) { finishVerify(m.result); return; }
        lastFail = m.result;
        if (--pending === 0) finishVerify(lastFail);
      };
      w.onerror = (e) => finishVerify({ ok: false, error: 'エンジンが異常終了しました：' + (e.message || '') });
      // メモリ上限は Worker 1つあたり 1024MiB（2つで最大 2GiB）。512MiB（エンジンの既定）では73手の煙詰で
      // 記録の表が足りず、509秒でも最初の詰みが出なかった。1024MiB では200.6秒で73手（2026-12-05）
      w.postMessage({ id: 1, fn: 'quality_length', arg: { document: doc, rule, seconds, dc, memory_mib: QUALITY_MEMORY_MIB } });
      return w;
    };
    verifyWorker = make(true);
    verifyWorker2 = make(false);
    return;
  }
  verifyWorker = new Worker('worker.js' + ASSET_VERSION);
  verifyWorker.onmessage = (e) => {
    const m = e.data;
    if (m.type === 'result') finishVerify(m.result);
    else if (m.type === 'candidate') showCandidate(m.data);
    else if (m.type === 'init_error') finishVerify({ ok: false, error: m.error });
  };
  verifyWorker.onerror = (e) => finishVerify({ ok: false, error: 'エンジンが異常終了しました：' + (e.message || '') });
  verifyWorker.postMessage({ id: 1, fn: 'verify_length', arg: { document: engineDocument(), rule, seconds } });
}

// 無駄合いの扱いの表示名
function verifyRuleName(rule) {
  return rule === 'exclude' ? '無駄合い除外（基準 v2）' : rule === 'exclude3' ? '無駄合い除外（基準 v3・試作）' : '無駄合い込み';
}

// 途中経過：この手数以内に詰むことは確認済み（最短・最長は確認中）。手順は候補として表示できる。
function showCandidate(c) {
  state.verifyCandidate = c;
  $('verify-candidate').textContent = c.first_mate
    ? '最初の詰み：' + c.plies + '手（' + c.elapsed_seconds.toFixed(1) + ' 秒で発見）。手順を磨いています'
    : '候補：' + c.plies + '手以内に詰み（最短は確認中、' + c.elapsed_seconds.toFixed(1) + ' 秒で発見）';
  $('verify-candidate').hidden = false;
  $('verify-show-candidate').hidden = false;
  if (state.verifyAuto) showCandidateLine();
}

function showCandidateLine() {
  const c = state.verifyCandidate;
  if (!c) return;
  if (c.first_mate) {
    // 品質優先の最初の詰み：手順を磨いている途中
    setLine({ main_line: c.main_line, main_line_text: c.main_line_text, plies: c.plies,
      end_hand_text: c.end_hand_text || '', alternatives: [], verified: false,
      label: '最初に見つけた詰み（' + c.plies + '手）',
      note: '品質優先で手順を磨いています（' + c.elapsed_seconds.toFixed(1) + ' 秒で発見）。玉方の応手はまだ最善とは限りません' }, 0);
    return;
  }
  setLine({ main_line: c.main_line, main_line_text: c.main_line_text, plies: c.plies,
    end_hand_text: c.end_hand_text || '', alternatives: [], verified: false,
    label: '手数検証の候補（' + c.plies + '手以内）',
    note: verifyRuleName($('verify-rule').value) +
      '：' + c.plies + '手以内に詰むことは確認済み。最短・最長は確認中' }, 0);
}

function stopVerify() {
  finishVerify({ ok: true, plies: null, reason: '利用者による停止' });
}

function finishVerify(r) {
  if (verifyWorker) { verifyWorker.terminate(); verifyWorker = null; }
  if (verifyWorker2) { verifyWorker2.terminate(); verifyWorker2 = null; }
  const then = state.verifyThen;
  state.verifyThen = null;
  if (then) setTimeout(then, 0);
  // 詰みの確認がまだ続く（または、この後に始める）ときは、自動検証の再開は詰みの確認の終わりに任せる
  if (typeof autoOnManualDone === 'function' && !state.solving) setTimeout(autoOnManualDone, 0);
  clearInterval(verifyTimer);
  $('verify-run').disabled = false;
  $('verify-stop').disabled = true;
  const el = $('verify-result');
  if (!r.ok) {
    el.textContent = '検証できません：' + r.error;
    el.className = 'verify-result ng';
    return;
  }
  if (r.plies == null) {
    el.textContent = '未確認：' + r.reason + '（手数を断定していません）' +
      (state.verifyCandidate ? '\n確認できた上限：' + state.verifyCandidate.plies + '手以内に詰み（手順は候補）' : '');
    el.className = 'verify-result ng';
    return;
  }
  if (r.quality) {
    // 品質優先：最短・最長は保証せず、独立した検査も行わない（確定とは表示しない）
    el.textContent = r.plies + '手の手順（品質優先・' + r.rule + '）\n' +
      '玉方は確かめた範囲で最も長く逃れる応手。最短・最長は保証なし、独立した検査は未実施' +
      (r.cut_short ? '（探索量の枠を過ぎた部分あり）' : '') +
      '\n最初の詰み：' + r.first_plies + '手（' + (r.first_seconds || 0).toFixed(1) + ' 秒）。駒余り：' + r.end_hand_text +
      '\n探索 ' + fmt(r.nodes) + ' 局面　' + r.elapsed_seconds.toFixed(1) + ' 秒';
    el.className = 'verify-result ok';
    state.verified = r;
    $('verify-show').hidden = false;
    if (state.verifyAuto) showVerifiedLine();
    return;
  }
  if (r.check_failed) {
    // 探索の結果が独立した検査と矛盾した：確定として表示しない
    el.textContent = '検証できません：' + r.check_text + '（探索の結果は ' + r.plies + '手）';
    el.className = 'verify-result ng';
    return;
  }
  el.textContent = r.plies + '手詰（確認済み・' + r.rule + '）\n' + (r.check_text || '独立した検査は未実施') + (r.ends_with_mudaai ? '\n最後の局面の玉方の応手は無駄合いのみ（以下無駄合い）' : '') +
    '\n攻め方最短・玉方最長。駒余り：' + r.end_hand_text +
    '\n探索 ' + fmt(r.nodes) + ' 局面　' + r.elapsed_seconds.toFixed(1) + ' 秒';
  el.className = 'verify-result ok';
  state.verified = r;
  $('verify-show').hidden = false;
  if (state.verifyAuto) showVerifiedLine();
}

function showVerifiedLine() {
  const r = state.verified;
  if (!r) return;
  // 変化の一覧は証明木からのものなので、検証の手順では表示しない
  setLine({ main_line: r.main_line, main_line_text: r.main_line_text, plies: r.plies,
    end_hand_text: r.end_hand_text, alternatives: [], verified: !r.quality,
    label: (r.quality ? '品質優先の手順（' : '手数検証の手順（') + r.rule + '）',
    // 品質優先の手順は無駄合いを除いた手順。説明文が「無駄合い込み」にならないよう、専用の説明を付ける
    note: r.quality ? '玉方は確かめた範囲で最も長く逃れる応手。最短・最長は保証なし、独立した検査は未実施。駒余り：' +
      r.end_hand_text + '\n最初の詰み ' + r.first_plies + '手（' + (r.first_seconds || 0).toFixed(1) + ' 秒）、探索 ' +
      fmt(r.nodes) + ' 局面　' + r.elapsed_seconds.toFixed(1) + ' 秒' +
      (r.cut_short ? '（探索量の枠を過ぎた部分あり）' : '') : undefined }, 0);
}

(function bindVerify() {
  $('verify-run').addEventListener('click', runVerify);
  $('verify-stop').addEventListener('click', stopVerify);
  $('verify-show').addEventListener('click', showVerifiedLine);
  $('verify-show-candidate').addEventListener('click', showCandidateLine);
})();
