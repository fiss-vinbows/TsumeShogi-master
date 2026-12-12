// 詰将棋AI 探索用 Web Worker。
// 画面とは別の処理で WebAssembly のエンジンを動かし、探索中も画面操作を受け付ける。
// 停止は画面側がこの Worker を終了（terminate）させて行う。

let exportsP = null;
let wasmMemory = null;

function init() {
  if (!exportsP) {
    exportsP = fetch('tsume_wasm.wasm' + (self.location.search || ''))
      .then((r) => {
        if (!r.ok) throw new Error('tsume_wasm.wasm を読み込めません（' + r.status + '）');
        return r.arrayBuffer();
      })
      .then((buf) =>
        WebAssembly.instantiate(buf, {
          env: {
            tsume_now_ms: () => performance.now(),
            tsume_progress: (nodes, elapsed, tt, depth, pn, dn) =>
              postMessage({ type: 'progress', nodes, elapsed, tt, depth, pn, dn }),
            // 手数の検証の途中経過（候補の手順、JSON 文字列）
            tsume_candidate: (ptr, len) => {
              const text = new TextDecoder().decode(new Uint8Array(wasmMemory.buffer, ptr, len));
              postMessage({ type: 'candidate', data: JSON.parse(text) });
            },
          },
        })
      )
      .then(({ instance }) => {
        wasmMemory = instance.exports.memory;
        return instance.exports;
      });
  }
  return exportsP;
}

// JSON を渡してエンジンの関数を呼び、結果の JSON を受け取る。
function call(w, fn, arg) {
  const bytes = new TextEncoder().encode(JSON.stringify(arg));
  const p = w.alloc(bytes.length);
  new Uint8Array(w.memory.buffer, p, bytes.length).set(bytes);
  w[fn](p, bytes.length);
  w.dealloc(p, bytes.length);
  const rp = w.result_ptr();
  const rl = w.result_len();
  return JSON.parse(new TextDecoder().decode(new Uint8Array(w.memory.buffer, rp, rl)));
}

onmessage = async (e) => {
  // 画面以外から届いた形式の違うメッセージは無視する
  if (!e.data || typeof e.data !== 'object' || !e.data.fn) return;
  const { id, fn, arg } = e.data;
  try {
    const w = await init();
    postMessage({ type: 'result', id, result: call(w, fn, arg) });
  } catch (err) {
    // エンジン内部の異常終了。以後この Worker は使わない。
    postMessage({ type: 'result', id, result: { ok: false, error: 'エンジン内部エラー：' + err }, fatal: true });
  }
};

init().then(
  () => postMessage({ type: 'ready' }),
  (err) => postMessage({ type: 'init_error', error: String(err) })
);
