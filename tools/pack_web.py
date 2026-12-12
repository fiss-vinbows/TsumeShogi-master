# ブラウザ版を Web サーバー（WordPress のレンタルサーバーなど）に置くための一式をフォルダにまとめる（zip にはしない）。
# 使い方：python tools/build_web.py の後に python tools/pack_web.py [フォルダ名（既定 tsume）]
# 出力：dist/<フォルダ名>/ に web/ の全ファイルと .htaccess（毎回作り直す。版番号は VERSION.txt）
# このフォルダをそのまま、サーバーの公開フォルダにアップロードすると https://サイト/.../<フォルダ名>/ で開ける。
# ファイルは相対パスで読むので、フォルダ名・置き場所は自由に変えてよい。
import os
import re
import shutil
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WEB = os.path.join(ROOT, 'web')
folder = sys.argv[1] if len(sys.argv) > 1 else 'tsume'

sw = open(os.path.join(WEB, 'sw.js'), encoding='utf-8').read()
m = re.search(r"const VERSION = '(\d+)'", sw)
if not m:
    sys.exit('web/sw.js に版番号がありません。先に python tools/build_web.py を実行してください')
version = m.group(1)
if not os.path.exists(os.path.join(WEB, 'tsume_wasm.wasm')):
    sys.exit('web/tsume_wasm.wasm がありません。先に python tools/build_web.py を実行してください')

# Apache 用の設定（レンタルサーバーの多くは Apache）。
# - .wasm の種類を正しく返す（今のエンジンの読み込み方では必須ではないが、念のため）
# - 画面とサービスワーカーは毎回新しいものを確かめる（更新したときに古い版が残らないように）
HTACCESS = """# 詰将棋AI（ブラウザ版）用の設定
AddType application/wasm .wasm
<IfModule mod_headers.c>
  <FilesMatch "^(sw\\.js|index\\.html)$">
    Header set Cache-Control "no-cache"
  </FilesMatch>
</IfModule>
"""

out = os.path.join(ROOT, 'dist', folder)
if os.path.exists(out):
    shutil.rmtree(out)  # 前回の一式が残らないよう作り直す
# 作業用の一時ファイル（_tmp_ で始まるもの）は入れない
shutil.copytree(WEB, out, ignore=shutil.ignore_patterns('_tmp_*'))
with open(os.path.join(out, '.htaccess'), 'w', encoding='utf-8', newline='\n') as f:
    f.write(HTACCESS)
with open(os.path.join(out, 'VERSION.txt'), 'w', encoding='utf-8') as f:
    f.write(version + '\n')
count = sum(len(files) for _, _, files in os.walk(out))
print(f'{out} を作りました（{count} ファイル、版 {version}）')
