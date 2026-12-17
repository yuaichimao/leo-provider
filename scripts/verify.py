#!/usr/bin/env python3
"""按 Agent2API 自动收录检查清单逐条核验。

清单来源：https://agent2api.dev/plugin-docs?tab=publish
"""
import json
import os
import sys
import time
import urllib.request

TOK = os.environ.get("GH_TOK", "")
REPO = "yuaichimao/leo-provider"
TAG = "v0.2.0"


def api(path):
    req = urllib.request.Request(
        "https://api.github.com/repos/" + REPO + path,
        headers={
            "Authorization": "token " + TOK,
            "Accept": "application/vnd.github+json",
        },
    )
    with urllib.request.urlopen(req, timeout=40) as r:
        return json.loads(r.read().decode())


def raw(name):
    """拉取仓库根目录的清单文件。

    raw.githubusercontent.com 在这个环境里偶发 TLS 握手中断，
    重试三次；仍失败就退回用 GitHub Contents API（带 token，更稳）。
    """
    url = f"https://raw.githubusercontent.com/{REPO}/main/{name}"
    last = None
    for _ in range(3):
        try:
            with urllib.request.urlopen(url, timeout=30) as r:
                return json.loads(r.read().decode())
        except Exception as e:
            last = e
            time.sleep(2)
    # 退回 API
    doc = api("/contents/" + name)
    import base64 as b64
    return json.loads(b64.b64decode(doc["content"]).decode())


def ok(cond):
    return "PASS" if cond else "FAIL"


fail = 0


def check(cond, text):
    global fail
    if not cond:
        fail += 1
    print(f"  [{ok(cond)}] {text}")


print("=== Agent2API 自动收录检查清单 ===")
print()

print("仓库层")
repo = api("")
check(repo["private"] is False, "仓库公开（Public）")
check(repo["archived"] is False, "未归档（Not archived）")
check("agent2api-plugin" in repo.get("topics", []), "已添加 Topic: agent2api-plugin")
print(f"        topics = {repo.get('topics')}")

print()
print("清单层")
files = {x["name"] for x in api("/contents")}
check("pack.json" in files, "根目录有 pack.json")
check("wasm.json" in files, "根目录有 wasm.json")

pack = raw("pack.json")
wasm = raw("wasm.json")
check(pack.get("protocol") == 1, "pack.json protocol = 1")
check(wasm.get("abi") == 1, "wasm.json abi = 1")
wild = [o for o in wasm["origins"] if "*" in o]
check(not wild, "origins 无通配符")
non_https = [o for o in wasm["origins"] if not o.startswith("https://")]
check(not non_https, "origins 全部为精确 https 域名")
check(isinstance(wasm.get("verified"), bool), "verified 是布尔值")
print(f"        verified = {wasm['verified']}（未跑通全链路前保持 false）")
print(f"        origins  = {len(wasm['origins'])} 个")
print(f"        requires = {len(wasm['requires'])} 项")

print()
print("Release 层")
rel = api("/releases/tags/" + TAG)
check(rel["draft"] is False, "Release 非 Draft")
check(rel["prerelease"] is False, "Release 非 Prerelease")
names = [a["name"] for a in rel["assets"]]
zips = [n for n in names if n.endswith("-wasm32-unknown-unknown.zip")]
check(bool(zips), "含 *-wasm32-unknown-unknown.zip 资产")
for n in names:
    size = next(a["size"] for a in rel["assets"] if a["name"] == n)
    print(f"        资产: {n} ({size} 字节)")
check(bool(zips) and pack["version"] in zips[0], f"资产名版本号与清单一致（{pack['version']}）")

print()
print("ID 层")
check(pack["id"] != "agent2api-providers", "未冒用官方 pack ID")
check(pack["id"] != "agent2api-providers-wasm", "未冒用官方 wasm ID")
print(f"        pack.id     = {pack['id']}")
print(f"        provider.id = {pack['providers'][0]['id']}")

print()
if fail == 0:
    print(f"=== 全部通过（{14} 项）===")
else:
    print(f"=== {fail} 项未通过 ===")
    sys.exit(1)