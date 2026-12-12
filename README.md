# TsumeShogimaster（詰将棋AI）

詰将棋を解くプログラムです。Rust で書いた探索エンジンを、次の3つの形で使えます。

- **コマンドライン版**（`tsume`）：問題ファイルを読んで解く
- **USI エンジン版**（`tsume_usi`）：ShogiGUI などに詰将棋エンジンとして登録する（`go mate`）
- **ブラウザ版**（`web/`）：WebAssembly で動く。盤面の編集、手順の再生、盤面画像・KIF の保存など
- **デスクトップ版**（`desktop/`）：ブラウザ版と同じ画面を専用のウィンドウで開く Windows アプリ

中合い・無駄合いの扱い、変化別詰の検査、特殊駒（独自の駒）の定義に対応しています。

- 作者のホームページ：https://fiss-vinbows.jp/
- ブラウザ版（インストール不要ですぐに使えます）：https://fiss-vinbows.jp/tsumeshogi-master/

## デスクトップ版を使う

1. **Releases** から `TsumeShogimaster_Desktop_v…_win64.zip` をダウンロードして、好きなフォルダに展開します。
2. `TsumeShogimaster.exe` をダブルクリックすると開きます。インストールは不要で、ネットに接続していなくても使えます。

Windows 10／11（64ビット）用です。Microsoft Edge WebView2 ランタイム（Windows 11 には標準で入っています）を使います。

## ShogiGUI で使う（エンジンの入手）

1. このリポジトリの **Releases** から `TsumeShogiAI_v…_win64.zip` をダウンロードして、好きなフォルダに展開します。
2. ShogiGUI のエンジン登録の画面で `tsume_usi.exe` を追加します（エンジン名は「TsumeShogi AI」）。
3. 詰将棋の解析（`go mate`）で使います。対局には対応していません。

Windows（64ビット）用です。設定の項目は `docs/USIエンジン_登録と比較の手順.txt` を見てください。

## 構成

| フォルダ | 内容 |
|---|---|
| `engine/` | 探索エンジン本体（ライブラリ）とテスト |
| `cli/` | コマンドライン版・USI エンジン版 |
| `wasm/` | ブラウザ版向けの WebAssembly の窓口 |
| `web/` | ブラウザ版の画面 |
| `desktop/` | デスクトップ版（Tauri。画面は `web/` を使う） |
| `tools/` | ブラウザ版の組み立て・配布用フォルダ作成などの補助 |
| `problems/` | テスト・計測用の問題 |
| `docs/` | 使い方・実装の覚え書き |

## ビルド

```
cargo build --release          # tsume.exe・tsume_usi.exe（出力先は build-out/）
cargo test --release           # テスト
python tools/build_web.py      # ブラウザ版（rustup target add wasm32-unknown-unknown が必要）
python -m http.server 8765 --directory web   # ブラウザ版を手元で開く
python tools/build_desktop.py  # デスクトップ版の exe と配布用 zip（dist/release/）
```

`python tools/pack_web.py` で、ブラウザ版をサーバーに置くための一式が `dist/tsume/` にできます。
ShogiGUI への登録は `docs/USIエンジン_登録と比較の手順.txt` を見てください。

## ライセンス

MIT ライセンスです（`LICENSE` を参照）。
