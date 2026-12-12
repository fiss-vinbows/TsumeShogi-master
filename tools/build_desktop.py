# デスクトップ版（Tauri）をビルドし、配布用の zip を dist/release/ に作る。
# 使い方：python tools/build_desktop.py
# 先にブラウザ版（web/）を作り直し、その中身を exe に入れる。
import re
import shutil
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent

# ブラウザ版の画面とエンジン（wasm）を最新にする
subprocess.run([sys.executable, str(root / "tools/build_web.py")], check=True)
subprocess.run(["cargo", "build", "--release", "-p", "tsume_desktop"], cwd=root, check=True)

conf = (root / "desktop/tauri.conf.json").read_text(encoding="utf-8")
version = re.search(r'"version":\s*"([^"]+)"', conf).group(1)

out_dir = root / "dist/release"
folder = out_dir / "TsumeShogimaster_Desktop"
if folder.exists():
    shutil.rmtree(folder)
folder.mkdir(parents=True)

shutil.copy(root / "build-out/release/tsume_desktop.exe", folder / "TsumeShogimaster.exe")
shutil.copy(root / "LICENSE", folder / "LICENSE")
(folder / "説明.txt").write_text(
    f"""TsumeShogimaster（詰将棋AI）デスクトップ版 v{version}

■ 使い方
・TsumeShogimaster.exe をダブルクリックすると、TsumeShogimaster のウィンドウが開く。
・インストールは不要。フォルダごと好きな場所に置いて使う（消すときはフォルダを削除する）。
・画面と機能はブラウザ版と同じ。ネットに接続していなくても使える。

■ 動作環境
・Windows 10／11（64ビット）。
・Microsoft Edge WebView2 ランタイムを使う（Windows 11 と、更新済みの Windows 10 には入っている）。
  起動しないときは、Microsoft の配布ページから「WebView2 ランタイム」を入れる。

■ 設定などの保存場所
・盤面の欄の折りたたみなどの設定は %LOCALAPPDATA%\\jp.fiss-vinbows.tsumeshogi に保存される。

■ リンク
・作者のホームページ：https://fiss-vinbows.jp/
・ブラウザ版：https://fiss-vinbows.jp/tsumeshogi-master/
・ソースコード：https://github.com/fiss-vinbows/TsumeShogi-master
""",
    encoding="utf-8",
)

zip_base = out_dir / f"TsumeShogimaster_Desktop_v{version}_win64"
shutil.make_archive(str(zip_base), "zip", out_dir, folder.name)
print(f"{zip_base}.zip を作りました（版 {version}）")
