// 作品検証（仕様 第11節・第12節、段階6）。
// 作意（基準手順）に沿って、余詰・最終手の別詰め・変同・同手数駒余り・作意より長く逃れる応手・
// 作意より短い詰みを調べる。探索とは別の Worker で実行し、停止できる。
// 検査の完了・未完了を区別して表示し、打ち切られた検査を「なし」と断定しない。
'use strict';

let workWorker = null;
let workTimer = null;

function runWork() {
  if (workWorker || !state.inputOk) return;
  const moves = state.sakui.moves;
  if (!moves.length) {
    $('work-result').textContent = '作意が登録されていません。先に作意を入力・登録してください。';
    $('work-result').className = 'verify-result ng';
    return;
  }
  if (typeof autoPauseForManual === 'function') autoPauseForManual();
  const rule = 'exclude';  // 無駄合いは除く前提（作品検証は基準 v2）
  const seconds = Math.max(5, Number($('work-seconds').value) || 300);
  const started = performance.now();
  $('work-run').disabled = true;
  $('work-stop').disabled = false;
  $('work-list').innerHTML = '';
  $('work-result').className = 'verify-result';
  $('work-result').textContent = '検証中…';
  workTimer = setInterval(() => {
    $('work-result').textContent = '検証中… ' + ((performance.now() - started) / 1000).toFixed(0) + ' 秒';
  }, 1000);
  workWorker = new Worker('worker.js' + ASSET_VERSION);
  workWorker.onmessage = (e) => {
    const m = e.data;
    if (m.type === 'result') finishWork(m.result);
    else if (m.type === 'init_error') finishWork({ ok: false, error: m.error });
  };
  workWorker.onerror = (e) => finishWork({ ok: false, error: 'エンジンが異常終了しました：' + (e.message || '') });
  workWorker.postMessage({ id: 1, fn: 'verify_work', arg: { document: engineDocument(), moves, rule, seconds } });
}

function stopWork() {
  finishWork({ ok: true, stopped: true });
}

function finishWork(r) {
  if (workWorker) { workWorker.terminate(); workWorker = null; }
  if (typeof autoOnManualDone === 'function') setTimeout(autoOnManualDone, 0);
  clearInterval(workTimer);
  $('work-run').disabled = false;
  $('work-stop').disabled = true;
  const el = $('work-result');
  if (!r.ok) {
    el.textContent = '検証できません：' + r.error;
    el.className = 'verify-result ng';
    return;
  }
  if (r.stopped) {
    el.textContent = '利用者による停止：検査は未完了です（見つからなかったことを「なし」とは断定しません）';
    el.className = 'verify-result ng';
    return;
  }
  state.work = r;
  const lines = [];
  lines.push('作意：' + r.reference_len + '手（終局：' + (r.reference_ends_in_mate ? '詰み' : '詰みではない') + '）　' + r.rule);
  lines.push(r.shortest != null ? '最短手数（攻め方最短・玉方最長）：' + r.shortest + '手' : '最短手数：未確認');
  if (r.shortest_leftovers) lines.push('全ての最善・最長手順の駒余り：' + leftoverSummary(r.shortest_leftovers));
  if (r.completed) {
    lines.push('検査完了：作意の全ての分岐（' + r.checked_moves + '手）を調べました。' +
      (r.findings.length ? '見つかった事柄は下の一覧のとおりです。' : '見つかった事柄はありません。'));
  } else {
    lines.push('検査未完了（' + (r.abort_reason || '上限') + '）：調べられなかった分岐が ' + r.unchecked +
      ' 手あります。見つからなかったことを「なし」とは断定しません。');
  }
  if (r.check_text) {
    // 探索の判定（詰むか・無駄合いか）を探索とは別の検査で確かめた結果
    lines.push('探索の判定 ' + r.check_count + ' 件：' + r.check_text +
      (r.check_failed ? '（検査と矛盾したため、この結果を確定として扱いません）' : ''));
  }
  lines.push('探索 ' + fmt(r.nodes) + ' 局面　' + r.elapsed_seconds.toFixed(1) + ' 秒');
  el.textContent = lines.join('\n');
  el.className = 'verify-result ' + (r.completed && !r.check_failed ? 'ok' : 'ng');
  // 一覧：最短手順（確認できた場合）と、見つかった事柄
  const items = [];
  if (r.shortest_leftovers) {
    r.shortest_leftovers.patterns.forEach((pt, j) => {
      items.push('<li data-work="lo:s:' + j + '">最善・最長手順（' + r.shortest + '手）駒余り：' + esc(pt.hand_text) + '　を表示</li>');
    });
  } else if (r.shortest != null && r.shortest_line_text.length) {
    items.push('<li data-work="shortest">最短手順（' + r.shortest + '手）を表示</li>');
  }
  r.findings.forEach((f, i) => {
    const where = (f.ply + 1) + '手目' + (f.move_text ? '　' + esc(f.move_text) : '');
    const plies = f.plies != null ? '（分岐から' + f.plies + '手）' : '';
    const hand = f.leftovers ? '　駒余り（全手順）：' + esc(leftoverSummary(f.leftovers))
      : (f.hand_text ? '　駒余り：' + esc(f.hand_text) : '');
    const clickable = f.full_line_text.length > f.ply;
    items.push('<li data-work="' + i + '"' + (clickable ? '' : ' class="plain"') + '><b>' + esc(f.kind_text) + '</b>：' + where + plies + hand + '</li>');
    if (f.leftovers && f.leftovers.patterns.length > 1) {
      f.leftovers.patterns.forEach((pt, j) => {
        items.push('<li data-work="lo:' + i + ':' + j + '" class="sub">　└ 駒余り：' + esc(pt.hand_text) + ' になる手順を表示</li>');
      });
    }
  });
  $('work-list').innerHTML = items.join('');
}

// 駒余りの列挙結果の要約（パターンを並べ、列挙の完了／未完了を添える）
function leftoverSummary(lo) {
  const pats = lo.patterns.map((p) => p.hand_text).join('／') || '不明';
  return pats + (lo.complete ? '（列挙完了）' : '（列挙未完了：他のパターンがある可能性）');
}

function showWorkItem(key) {
  const r = state.work;
  if (!r) return;
  if (key.startsWith('lo:')) {
    // 駒余りのパターンの例の手順（初形からの手順）
    const [, which, j] = key.split(':');
    const lo = which === 's' ? r.shortest_leftovers : r.findings[Number(which)].leftovers;
    const pt = lo && lo.patterns[Number(j)];
    if (!pt) return;
    const start = pt.full_line_text.length - pt.line_text.length;
    setLine({ main_line: pt.full_line, main_line_text: pt.full_line_text, plies: pt.full_line_text.length,
      end_hand_text: pt.hand_text, alternatives: [], verified: which === 's',
      label: '作品検証：駒余り「' + pt.hand_text + '」になる最善・最長手順の例',
      note: '駒余り：' + pt.hand_text + '（' + (lo.complete ? '全手順の列挙は完了' : '全手順の列挙は未完了') + '）' }, start);
    return;
  }
  if (key === 'shortest') {
    setLine({ main_line: r.shortest_line, main_line_text: r.shortest_line_text, plies: r.shortest,
      end_hand_text: r.shortest_hand_text || '', alternatives: [], verified: true,
      label: '作品検証の最短手順（' + r.rule + '）' }, 0);
    return;
  }
  const f = r.findings[Number(key)];
  if (!f || f.full_line_text.length <= f.ply) return;
  setLine({ main_line: f.full_line, main_line_text: f.full_line_text, plies: f.full_line_text.length,
    end_hand_text: f.hand_text || '', alternatives: [], verified: false,
    label: '作品検証：' + f.kind_text + '（' + (f.ply + 1) + '手目から）',
    note: '作意を' + f.ply + '手進めた局面からの分岐。駒余り：' + (f.hand_text || '不明') + '（この手順での結果）' }, f.ply);
}

(function bindWork() {
  $('work-run').addEventListener('click', runWork);
  $('work-stop').addEventListener('click', stopWork);
  $('work-list').addEventListener('click', (e) => {
    const li = e.target.closest('li[data-work]');
    if (li) showWorkItem(li.dataset.work);
  });
})();
