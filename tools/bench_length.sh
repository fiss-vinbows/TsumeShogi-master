#!/usr/bin/env bash
# 手数の検証の簡易ベンチマーク（調査用）。
# 環境変数で探索の設定を変えて実行し、候補の時刻と確定までの時間を1行ずつ表示する。
# 使い方：bash tools/bench_length.sh [ラベル]
cd "$(dirname "$0")/.." || exit 1
exe=build-out/release/tsume.exe
label=${1:-}

run() {
  local name=$1; shift
  local out
  out=$(TSUME_DEBUG=1 "$exe" "$@" --length exclude --memory-mib 8192 2>&1)
  local first last fin
  first=$(echo "$out" | grep -m1 '^候補' | sed -E 's/候補：([0-9]+)手以内.*、([0-9.]+) 秒.*/\1手@\2s/')
  last=$(echo "$out" | grep '^候補' | tail -1 | sed -E 's/候補：([0-9]+)手以内.*、([0-9.]+) 秒.*/\1手@\2s/')
  fin=$(echo "$out" | grep -E '^結果' | sed -E 's/結果：//; s/（.*//')
  local t n1 nt
  t=$(echo "$out" | grep '経過' | sed -E 's/.*経過：([0-9.]+) 秒.*/\1/')
  # 最初の候補が出た時点の探索局面数（その直後の「確認中」の行）と、全体の局面数
  n1=$(echo "$out" | grep -A1 -m1 '^候補' | grep '確認中' | sed -E 's/.*探索 ([0-9]+) 局面.*/\1/')
  nt=$(echo "$out" | grep '探索局面数' | sed -E 's/探索局面数：([0-9]+).*/\1/')
  printf '%s %-8s 最初 %-10s(%s局面) 最後 %-10s %s %ss(%s局面)\n' "$label" "$name" "$first" "$n1" "$last" "$fin" "$t" "$nt"
}

run 報告問題 problems/regress_01_hisha2.json --seconds 120
run 寿530 problems/kotobuki.json --start-ply 530 --seconds 30
run 寿560 problems/kotobuki.json --start-ply 560 --seconds 60
