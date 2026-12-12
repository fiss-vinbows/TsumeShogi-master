// 詰将棋AI のオフライン用サービスワーカー（tools/build_web.py が版番号とファイル一覧を埋め込んで web/sw.js を作る）。
// - 初回の表示時に、画面・エンジン（WebAssembly）・サンプル問題をブラウザの保存領域に取り込む。
// - ネットにつながるときは常に新しいファイルを取得して保存し直す（ネットワーク優先）。
//   つながらないときは保存したファイルを使う（オフライン起動）。
// - 版が変わったら古い保存領域を消す。ブラウザの保存データが削除されても、次の接続時に取り込み直す。
'use strict';

const VERSION = '20261212204738';
const CACHE = 'tsume-' + VERSION;
const ASSETS = ["./", "index.html", "style.css", "app.js", "custom.js", "sakui.js", "work.js", "verify.js", "boardedit.js", "auto.js", "shot.js", "worker.js", "tsume_wasm.wasm", "problems/index.json"];

self.addEventListener('install', (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(ASSETS)).then(() => self.skipWaiting()));
});

self.addEventListener('activate', (e) => {
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k.startsWith('tsume-') && k !== CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (e) => {
  const req = e.request;
  if (req.method !== 'GET' || new URL(req.url).origin !== self.location.origin) return;
  e.respondWith(
    fetch(req)
      .then((res) => {
        if (res.ok) {
          const copy = res.clone();
          caches.open(CACHE).then((c) => c.put(req, copy));
        }
        return res;
      })
      // つながらないとき：保存したファイル（読み込みアドレスの版番号は区別しない）
      .catch(() => caches.match(req, { ignoreSearch: true }).then((r) => r || Promise.reject(new Error('offline'))))
  );
});

// 画面からの問い合わせ：オフラインに必要なファイルが全て保存されているか
self.addEventListener('message', (e) => {
  if (!e.data || e.data.type !== 'offline-status') return;
  caches.open(CACHE)
    .then((c) => Promise.all(ASSETS.map((a) => c.match(a, { ignoreSearch: true }).then((r) => !!r))))
    .then((have) => {
      const cached = have.filter((x) => x).length;
      e.source.postMessage({ type: 'offline-status', version: VERSION, cached, total: ASSETS.length });
    });
});
