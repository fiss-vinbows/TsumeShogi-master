"""ブラウザ版の組み立て：WebAssembly 版をビルドし、web/ にエンジンとサンプル問題（web_samples/）を配置する。
実行：python tools/build_web.py
"""
import json
import shutil
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parent.parent
web = root / "web"

subprocess.run(
    ["cargo", "build", "--release", "--target", "wasm32-unknown-unknown", "-p", "tsume_wasm"],
    cwd=root, check=True,
)
shutil.copy(root / "build-out/wasm32-unknown-unknown/release/tsume_wasm.wasm", web / "tsume_wasm.wasm")

# ブラウザ版のサンプル問題は web_samples/ の *.json（空なら一覧も空）。
# problems/ はテスト・ベンチマーク用で、ブラウザ版（アップロードする一式）には入れない。
dst = web / "problems"
if dst.exists():
    shutil.rmtree(dst)  # 前回のサンプルの写しが残らないよう作り直す（web/problems/ は生成物）
dst.mkdir()
index = []
for p in sorted((root / "web_samples").glob("*.json")):
    shutil.copy(p, dst / p.name)
    doc = json.loads(p.read_text(encoding="utf-8"))
    title = (doc.get("source") or {}).get("title") or p.stem
    index.append({"file": p.name, "title": title})
# 寿を先頭に
index.sort(key=lambda x: (0 if x["file"] == "kotobuki.json" else 1, x["file"]))
(dst / "index.json").write_text(json.dumps(index, ensure_ascii=False, indent=2), encoding="utf-8")
# 更新したファイルが確実に読み込まれるよう、index.html の読み込みアドレスに版番号を付ける
import re, time
html = web / "index.html"
ver = time.strftime("%Y%m%d%H%M%S")
text = re.sub(r'\?v=[^"]*"', f'?v={ver}"', html.read_text(encoding="utf-8"))
html.write_text(text, encoding="utf-8")
# オフライン用のサービスワーカー：画面・エンジン・サンプル問題の一覧を版番号付きで書き出す
assets = ["./", "index.html", "style.css", "app.js", "custom.js", "sakui.js", "work.js", "verify.js",
          "boardedit.js", "auto.js", "shot.js", "worker.js", "tsume_wasm.wasm", "problems/index.json"] +          ["problems/" + x["file"] for x in index]
sw_tpl = (root / "tools" / "sw_template.js").read_text(encoding="utf-8")
sw = sw_tpl.replace("__VERSION__", ver).replace("__ASSETS__", json.dumps(assets, ensure_ascii=False))
(web / "sw.js").write_text(sw, encoding="utf-8")
print(f"web/ を更新しました（サンプル {len(index)} 問、版 {ver}）")
