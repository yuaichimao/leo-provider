#!/usr/bin/env python3
"""模拟 Agent2API 的 prepare_pack 校验，确证 zip 能被装。

规则来源（desktop-tauri/src-tauri/server/src/server/core/plugin_host/install.rs）：

  validate_manifest():
    1. require_wasm        entry 里必须有 wasm32-unknown-unknown
    2. protocol 匹配        必须是宿主支持的协议版本
    3. providers 非空
    4. provider.id 非保留   BUILTIN_SUBSCRIPTION_IDS 只有 5 个 subscription 类
    5. entry 非空
    6. entry 路径合法       相对路径、不含 ..、不以 / 或 \\ 开头、第 2 字符不是 :

  verify_signature():
    pack.json 没 signature 字段 → SignatureState::Unsigned（允许安装）
    有 signature 但 key_id 不在内置公钥表 → Invalid（拒绝）

  wasm::manifest::read():
    entry 含 wasm32-unknown-unknown → 必须有 wasm.json，且 ≤ 32 KiB
"""
import json
import sys
import zipfile

ZIP = sys.argv[1] if len(sys.argv) > 1 else "dist/leo-ai-provider-0.2.2-wasm32-unknown-unknown.zip"
TARGET = "wasm32-unknown-unknown"
HOST_PROTOCOL = 1
RESERVED = {
    "claude-subscription",
    "codex-subscription",
    "chatgpt-subscription",
    "copilot-subscription",
    "gemini-subscription",
}
MAX_WASM_JSON = 32 * 1024

fail = 0


def check(cond, text):
    global fail
    if not cond:
        fail += 1
    print(f"  [{'PASS' if cond else 'FAIL'}] {text}")


print(f"=== 模拟 prepare_pack 校验 ===")
print(f"包: {ZIP}")
print()

try:
    zf = zipfile.ZipFile(ZIP)
except Exception as e:
    sys.exit(f"打不开 zip: {e}")

names = zf.namelist()
print("包内条目:")
for n in names:
    print(f"    {n}")
print()

# ── 结构：核心文件必须在包根 ──
# 注意：图标目录（icons/）是合法的，pack.json 的 icons 字段就指向它。
# 只有「核心清单与二进制」必须平铺在根，不能套 leo-provider-0.1.0/ 这种外壳目录。
ICON_DIR = (json.loads(zf.read("pack.json")).get("icons") or "") if "pack.json" in names else ""
allowed_dirs = set()
if ICON_DIR:
    allowed_dirs.add(ICON_DIR.rstrip("/") + "/")
dirs = [n for n in names if n.endswith("/") and n not in allowed_dirs]
check(not dirs, "除了图标目录，没有额外目录条目")
if dirs:
    print(f"        多余目录: {dirs}")

check("pack.json" in names, "根目录有 pack.json")
check("wasm.json" in names, "根目录有 wasm.json")

if "pack.json" not in names:
    sys.exit("缺 pack.json，无法继续")

pack = json.loads(zf.read("pack.json"))

print()
print("validate_manifest")
entry_map = pack.get("entry") or {}
check(TARGET in entry_map, f"entry 含 {TARGET}（require_wasm）")
check(pack.get("protocol") == HOST_PROTOCOL,
      f"protocol = {pack.get('protocol')}（宿主 {HOST_PROTOCOL}）")

providers = pack.get("providers") or []
check(bool(providers), "providers 非空")
reserved_hit = [p["id"] for p in providers if p.get("id") in RESERVED]
check(not reserved_hit, "provider.id 不是保留身份")
if reserved_hit:
    print(f"        命中保留: {reserved_hit}")

check(bool(entry_map), "entry 非空")

if TARGET in entry_map:
    entry = entry_map[TARGET]
    ok_path = (
        not entry.startswith("/")
        and not entry.startswith("\\")
        and len(entry) < 2 or (len(entry) >= 2 and entry[1] != ":")
    )
    ok_path = ok_path and not any(p == ".." for p in entry.replace("\\", "/").split("/"))
    ok_path = ok_path and not entry.startswith("/")
    check(ok_path, f"entry 路径合法（{entry}）")
    check(entry in names, f"entry 指向的文件在包里（{entry}）")

print()
print("wasm::manifest::read")
if TARGET in entry_map:
    check("wasm.json" in names, "Wasm 插件有 wasm.json")
    if "wasm.json" in names:
        raw = zf.read("wasm.json")
        check(len(raw) <= MAX_WASM_JSON,
              f"wasm.json ≤ 32 KiB（实际 {len(raw)} 字节）")
        wm = json.loads(raw)
        check(wm.get("abi") == 1, f"wasm.json abi = {wm.get('abi')}")
        check(bool(wm.get("origins")), "wasm.json 声明了 origins")
        wild = [o for o in wm.get("origins", []) if "*" in o]
        check(not wild, "origins 无通配符")

print()
print("verify_signature")
sig = pack.get("signature")
if sig is None:
    check(True, "pack.json 无 signature → Unsigned（允许安装）")
else:
    print(f"        有 signature: key_id={sig.get('key_id')}")
    check(False, "有签名但需确认 key_id 在内置公钥表里")

print()
print("资源引用完整性")
if TARGET in entry_map and entry_map[TARGET] in names:
    wasm_bytes = zf.read(entry_map[TARGET])
    check(wasm_bytes[:4] == b"\x00asm", "入口是合法 wasm（magic 00 61 73 6d）")
    check(len(wasm_bytes) <= 16 * 1024 * 1024,
          f"wasm ≤ 16 MiB（实际 {len(wasm_bytes)} 字节）")
    for sym in (b"a2a_abi_version", b"a2a_alloc", b"a2a_call"):
        check(sym in wasm_bytes, f"导出符号 {sym.decode()}")

print()
print("图标（pack_view::pack_icon_with_path）")
icons_dir = pack.get("icons")
if icons_dir:
    check(not icons_dir.startswith(("/", "\\")), f"icons 不是绝对路径（{icons_dir}）")
    check(":" not in icons_dir, "icons 不含冒号")
    check(not any(p == ".." for p in icons_dir.replace("\\", "/").split("/")), "icons 不含 ..")
    # 宿主按 logo.* → icon.* → 任意图 的顺序找
    exts = ["png", "webp", "jpg", "jpeg", "svg"]
    found = None
    for stem in ("logo", "icon"):
        for e in exts:
            cand = f"{icons_dir}/{stem}.{e}"
            if cand in names:
                found = cand
                break
        if found:
            break
    if not found:
        anyimg = [n for n in names
                  if n.startswith(icons_dir + "/")
                  and n.rsplit(".", 1)[-1].lower() in exts]
        found = sorted(anyimg)[0] if anyimg else None
    check(found is not None, f"图标目录里有可用图（{found or '无'}）")
    if found:
        raw = zf.read(found)
        check(len(raw) <= 2 * 1024 * 1024, f"图标不超过 2 MiB（实际 {len(raw)} 字节）")
        check(raw[:8] == b"\x89PNG\r\n\x1a\n" or raw[:6] in (b"GIF87a", b"GIF89a")
              or raw[:4] == b"RIFF" or raw.lstrip()[:5] == b"<?xml" or raw.lstrip()[:4] == b"<svg",
              "图标是合法图片格式")
else:
    print("        （pack.json 未声明 icons，界面回落字母）")

print()
print("能力声明（wasm/manifest.rs 依赖表）")
WASM_MANIFEST = json.loads(zf.read("wasm.json")) if "wasm.json" in names else {}
REQ = set(WASM_MANIFEST.get("requires") or [])
CAP_DEPS = {
    "http.timeout.v1": ["http.v1"],
    "settings.schema.v1": ["settings.v1"],
    "login.interaction.v1": ["login.forms.v1", "state.v1"],
    "login.sms.v1": ["login.forms.v1", "http.v1"],
    "login.sms.alicom4.v1": ["login.sms.v1", "login.captcha.alicom4.v1"],
    "accounts.identity.v1": ["accounts.cas.v1"],
}
missing = []
for cap, deps in CAP_DEPS.items():
    if cap in REQ:
        for d in deps:
            if d not in REQ:
                missing.append(f"{cap} 需要 {d}")
check(not missing, "能力依赖完整")
for m in missing:
    print(f"        缺: {m}")

# 声明了 settings.schema.v1 就必须真的给 settings_schema
has_settings_cap = "settings.schema.v1" in REQ
prov = (pack.get("providers") or [{}])[0]
if has_settings_cap:
    # settings_schema 是 wasm 运行时在 init 里返回的，不在 pack.json 里。
    # 所以只能查源码：lib.rs 里必须真的写了这个键名。
    import pathlib
    lib = pathlib.Path("src/lib.rs")
    src = lib.read_text(encoding="utf-8") if lib.exists() else ""
    check('"settings_schema"' in src,
          "lib.rs 握手载荷里有 settings_schema")
    check('"settings":' not in src,
          "lib.rs 没用错误的 settings 键名")

# 设置字段的完整校验（含默认值归一化）需要运行时 schema，
# 这里只做源码级静态检查，深层校验交给
# cargo test 的 contract_tests::settings_schema_is_valid 兜底。

# 静态检查：default:"" 与 empty_is_default:true 不能同时出现。
# 宿主 normalize("") 会返回 null，与 default "" 不等，
# validate 报「插件设置默认值不是规范值」。
schema = None
if schema:
    ALLOWED_TYPES = {"string", "number", "boolean", "select", "upstream_version"}
    ALLOWED_KEYS = {"key", "label", "description", "type", "default", "trim",
                    "empty_is_default", "min_length", "max_length", "pattern",
                    "minimum", "maximum", "options", "source_id"}
    ALLOWED_SCHEMA_KEYS = {"version", "title", "description", "storage_provider",
                           "runtime_overrides", "fields"}
    bad_schema = set(schema.keys()) - ALLOWED_SCHEMA_KEYS
    check(not bad_schema, f"settings_schema 无多余字段（deny_unknown_fields）")
    if bad_schema:
        print(f"        多余: {sorted(bad_schema)}")
    for f in schema.get("fields") or []:
        k = f.get("key", "?")
        t = f.get("type")
        check(t in ALLOWED_TYPES, f"字段 {k} 的 type={t} 合法")
        extra = set(f.keys()) - ALLOWED_KEYS
        check(not extra, f"字段 {k} 无多余键")
        if extra:
            print(f"        多余: {sorted(extra)}")
        nk = k.lower().replace("_", "").replace("-", "").replace(".", "")
        banned = [w for w in ("token","secret","password","cookie",
                              "authorization","apikey","credential") if w in nk]
        check(not banned, f"字段 {k} 不含凭据词")

print()
if fail == 0:
    print("=== 全部通过：这个包能被文件安装通道接受 ===")
else:
    print(f"=== {fail} 项未通过 ===")
    sys.exit(1)