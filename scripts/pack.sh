#!/usr/bin/env bash
# 打包成 Agent2API 规范的 zip。
#
# ══════════════════════════════════════════════════════════════
# 包内结构（严格按官方 wasm/build.mjs）
# ══════════════════════════════════════════════════════════════
#
#   pack.json
#   wasm.json
#   leo.wasm
#
# **文件直接放在 zip 根，不套任何目录。**
#
# 官方 build.mjs 的代码是：
#
#   const bytes = zip([
#     ['pack.json', ...],
#     ['wasm.json', permissions],
#     [entry, module],
#     ...icons,
#     ...licenses,
#   ])
#
# 全部是相对包根的路径。网关会把 zip 解到 plugins/<id>/<version>/，
# 然后直接读 pack.json —— 如果多套一层 leo-provider-0.1.0/，
# 它读不到，安装就失败。
#
# ── entry 字段 ──
#
# pack.json 的 entry 是「wasm 文件名」，不是目录：
#
#   "entry": { "wasm32-unknown-unknown": "leo.wasm" }
#
# 所以 wasm 产物必须改名成 leo.wasm 才能对得上。
#
# ── 文件名格式 ──
#
#   {id}-{version}-wasm32-unknown-unknown.zip
#
# 后台巡检按这个模式匹配资产。

set -euo pipefail

cd "$(dirname "$0")/.."

ID=$(python3 -c "import json;print(json.load(open('pack.json'))['id'])")
VERSION=$(python3 -c "import json;print(json.load(open('pack.json'))['version'])")
ENTRY=$(python3 -c "
import json
m = json.load(open('pack.json'))
print(m['entry']['wasm32-unknown-unknown'])
")

TARGET=wasm32-unknown-unknown
CRATE=$(python3 -c "
import re
name = open('Cargo.toml').read()
m = re.search(r'^name\s*=\s*\"([^\"]+)\"', name, re.M)
print(m.group(1).replace('-', '_'))
")

BUILT="${CARGO_TARGET_DIR:-target}/${TARGET}/release/${CRATE}.wasm"
OUT_NAME="${ID}-${VERSION}-${TARGET}"
STAGE="dist/_stage"

# zip 命令探测：优先原生 zip，没有则回退到 Windows 自带 bsdtar（tar.exe -a -c -f）
if command -v zip >/dev/null 2>&1; then
  ZIP_BIN="zip"
elif [ -x "/c/Windows/System32/tar.exe" ]; then
  ZIP_BIN="/c/Windows/System32/tar.exe"
else
  echo "找不到 zip 或 Windows tar.exe" >&2
  exit 1
fi
echo "zip 工具: $ZIP_BIN"

echo "=== 编译 ==="
cargo build --release --target "$TARGET"

if [ ! -f "$BUILT" ]; then
  echo "找不到产物: $BUILT" >&2
  exit 1
fi

SIZE=$(stat -c%s "$BUILT")
echo "wasm 大小: ${SIZE} 字节"

# 规范上限：.wasm <= 16 MiB，ZIP <= 24 MiB
if [ "$SIZE" -gt 16777216 ]; then
  echo "wasm 超过 16 MiB 上限" >&2
  exit 1
fi

echo "=== 校验清单 ==="
python3 - <<'PY'
import json, sys

pack = json.load(open('pack.json'))
wasm = json.load(open('wasm.json'))

# pack.json 必填
for key in ['id', 'name', 'version', 'protocol', 'entry', 'providers']:
    if key not in pack:
        sys.exit(f'pack.json 缺少 {key}')
if pack['protocol'] != 1:
    sys.exit('protocol 必须是 1')

# entry 必须指向 wasm32 目标且是纯文件名
entry = pack['entry'].get('wasm32-unknown-unknown')
if not entry:
    sys.exit('pack.json 的 entry 缺少 wasm32-unknown-unknown')
for bad in ('..', ':', '\\'):
    if bad in entry:
        sys.exit(f'entry 路径非法: {entry}')
if entry.startswith('/'):
    sys.exit(f'entry 不能是绝对路径: {entry}')
if '/' in entry:
    sys.exit(f'entry 必须是包根下的文件名，不能带目录: {entry}')

# wasm.json 必填
for key in ['abi', 'requires', 'origins', 'memory_mib', 'concurrency']:
    if key not in wasm:
        sys.exit(f'wasm.json 缺少 {key}')
if wasm['abi'] != 1:
    sys.exit('abi 必须是 1')

# origins 不得有通配符
for origin in wasm['origins']:
    if '*' in origin:
        sys.exit(f'origins 不允许通配符: {origin}')
    if not origin.startswith('https://'):
        sys.exit(f'origins 必须是精确 https 域名: {origin}')

if not isinstance(wasm.get('verified'), bool):
    sys.exit('verified 必须是布尔值')

print(f'清单校验通过：{len(pack["providers"])} 个 provider，'
      f'{len(wasm["origins"])} 个 origin，entry={entry}')
PY

echo "=== 打包 ==="
rm -rf "$STAGE" "dist/${OUT_NAME}.zip" "dist/${OUT_NAME}.zip.sha256"
mkdir -p "$STAGE"

# 平铺到包根，不建子目录
cp pack.json "$STAGE/"
cp wasm.json "$STAGE/"
cp "$BUILT" "$STAGE/$ENTRY"

# 可选：带上 README 与许可证（同样放包根）
[ -f README.md ] && cp README.md "$STAGE/"
[ -f LICENSE ] && cp LICENSE "$STAGE/"

# 图标目录：pack.json 的 icons 字段指向它，必须保留目录结构
ICONS=$(python3 -c "import json;print(json.load(open('pack.json')).get('icons') or '')")
if [ -n "$ICONS" ] && [ -d "$ICONS" ]; then
  cp -r "$ICONS" "$STAGE/"
  echo "已打包图标目录: $ICONS/"
fi

# ── 逐个加入包根文件 ──
# 不用通配符：LICENSE 没有扩展名，*.md 匹配不到它，会导致漏包。
if [ "$ZIP_BIN" = "zip" ]; then
  for f in pack.json wasm.json "$ENTRY" README.md LICENSE; do
    if [ -f "$STAGE/$f" ]; then
      ( cd "$STAGE" && "$ZIP_BIN" -q -j "../${OUT_NAME}.zip" "$f" )
    fi
  done
  # 图标目录：保留 icons/ 前缀（pack.json 的 icons 指向它）
  if [ -n "$ICONS" ] && [ -d "$STAGE/$ICONS" ]; then
    ( cd "$STAGE" && "$ZIP_BIN" -q -r "../${OUT_NAME}.zip" "$ICONS" )
  fi
else
  # bsdtar：一次性打包全部条目（追加模式不支持 zip，必须单次 -c）
  FILES=()
  for f in pack.json wasm.json "$ENTRY" README.md LICENSE; do
    [ -f "$STAGE/$f" ] && FILES+=("$f")
  done
  [ -n "$ICONS" ] && [ -d "$STAGE/$ICONS" ] && FILES+=("$ICONS")
  ( cd "$STAGE" && "$ZIP_BIN" -a -c -f "../${OUT_NAME}.zip" "${FILES[@]}" )
fi
rm -rf "$STAGE"

cd dist
sha256sum "${OUT_NAME}.zip" | awk '{print $1}' > "${OUT_NAME}.zip.sha256"

ZIP_SIZE=$(stat -c%s "${OUT_NAME}.zip")
echo
echo "=== 完成 ==="
echo "  包    : dist/${OUT_NAME}.zip"
echo "  大小  : ${ZIP_SIZE} 字节"
echo "  sha256: $(cat "${OUT_NAME}.zip.sha256")"
echo
echo "=== 包内结构（必须全部在根目录）==="
unzip -l "${OUT_NAME}.zip"
echo
echo "安装方式：Agent2API → 插件 → 更多操作 → 从文件安装"
echo "发布方式：作为 Release 资产上传，文件名不要改"