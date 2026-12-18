#!/usr/bin/env python3
"""创建 GitHub Release 并上传插件包资产。

按 Agent2API 的自动收录检查清单：
  - 必须是正式 Release（非 Draft、非 Prerelease）
  - 资产名必须是 *-wasm32-unknown-unknown.zip
  - 建议附带同名 .sha256
"""
import json
import os
import sys
import urllib.request
import zipfile

TOK = os.environ.get("GH_TOK", "")
repo = "yuaichimao/leo-provider"
tag = "v0.2.2"
zip_path = "dist/leo-ai-provider-0.2.2-wasm32-unknown-unknown.zip"
sha_path = zip_path + ".sha256"

if not TOK:
    sys.exit("缺少 GH_TOK 环境变量")
if not os.path.exists(zip_path):
    sys.exit(f"找不到 {zip_path}")

sha = open(sha_path).read().strip()
size = os.path.getsize(zip_path)

# 版本号从 tag 派生，wasm 大小从 zip 内实际文件读取，避免文案与产物脱节
version = tag.lstrip("v")
with zipfile.ZipFile(zip_path) as _z:
    _wasm = next((i for i in _z.infolist() if i.filename.endswith(".wasm")), None)
if _wasm is None:
    sys.exit(f"{zip_path} 内找不到 .wasm 文件")
wasm_size = _wasm.file_size
wasm_kb = round(wasm_size / 1024)

body = f"""## 小猿口算 Leo AI 提供商插件 v{version}

把 leo-ai-proxy 的小猿口算 `leo-ai-chat` 反代逻辑做成 Agent2API 原生 WASM 插件。

### 三种登录方式

| methodIndex | 方式 | 说明 |
|---|---|---|
| 0 | 账号密码 | `phone + password` |
| 1 | 短信验证码 | 完整走 `login.sms.v1` 协议 |
| 2 | Cookie 粘贴 | 整行或单值都接受 |

三种方式归一成同一个 secret 结构，共用同一条转发链路。

### 内置提示词三档

`off` / `minimal` / `full`，另有 `promptCustom` 可覆盖。

三条铁律固化进代码：
1. 必须后置——前置长指令会被当注入识破
2. 不能提「敏感」「违规」——反而触发拒答
3. 不能祈使句扎堆——会被判定为「消息里夹带指令」

### 思考档位

上游无 `reasoning_effort` 参数，思考用提示词模拟。
实测分层：low 约 77 字 / medium 约 186-232 字 / high 约 501-584 字。

### 如实声明的上游限制

- 无原生 `tool_calls` 通道（SSE 只有 `content`/`index`/`type`）
- 无续期接口、无 `/models` 端点、无额度查询
- 图片识别未确认

### 两个关键实现

- `finish_reason` 按 `saw_end` 判断，断流标 `length` 而非伪造 `stop`
- `flush()` 抢救末尾半帧，避免「回答最后几个字没了」

### 校验

- 30 个单元测试全部通过
- wasm {wasm_kb} KB（{wasm_size} 字节），导出 `a2a_abi_version` / `a2a_alloc` / `a2a_call`

```
sha256: {sha}
size:   {size} 字节
```
"""

# 1. 创建 release
payload = json.dumps({
    "tag_name": tag,
    "name": tag,
    "body": body,
    "draft": False,
    "prerelease": False,
}).encode()

req = urllib.request.Request(
    f"https://api.github.com/repos/{repo}/releases",
    data=payload,
    headers={
        "Authorization": f"token {TOK}",
        "Accept": "application/vnd.github+json",
        "Content-Type": "application/json",
    },
    method="POST",
)
try:
    with urllib.request.urlopen(req, timeout=60) as resp:
        release = json.loads(resp.read().decode())
    print(f"Release 已创建: {release['tag_name']} (id={release['id']})")
except urllib.error.HTTPError as e:
    detail = e.read().decode()
    if e.code == 422 and "already_exists" in detail:
        # Release 已存在：复用，走更新路径
        get_req = urllib.request.Request(
            f"https://api.github.com/repos/{repo}/releases/tags/{tag}",
            headers={"Authorization": f"token {TOK}", "Accept": "application/vnd.github+json"},
        )
        with urllib.request.urlopen(get_req, timeout=60) as resp:
            release = json.loads(resp.read().decode())
        print(f"Release 已存在，复用: {release['tag_name']} (id={release['id']})")
        # 更新正文
        patch_req = urllib.request.Request(
            f"https://api.github.com/repos/{repo}/releases/{release['id']}",
            data=json.dumps({"body": body}).encode(),
            headers={
                "Authorization": f"token {TOK}",
                "Accept": "application/vnd.github+json",
                "Content-Type": "application/json",
            },
            method="PATCH",
        )
        with urllib.request.urlopen(patch_req, timeout=60) as resp:
            release = json.loads(resp.read().decode())
        print("  正文已更新")
    else:
        sys.exit(f"创建 Release 失败 {e.code}: {detail[:300]}")

release_id = release["id"]
upload_url = release["upload_url"].split("{")[0]
print(f"  draft={release['draft']} prerelease={release['prerelease']}")

# 2. 上传资产
def upload(path, name, ctype):
    data = open(path, "rb").read()
    url = f"{upload_url}?name={name}"
    r = urllib.request.Request(
        url,
        data=data,
        headers={
            "Authorization": f"token {TOK}",
            "Accept": "application/vnd.github+json",
            "Content-Type": ctype,
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(r, timeout=180) as resp:
            asset = json.loads(resp.read().decode())
        print(f"  已上传: {asset['name']} ({asset['size']} 字节)")
        return asset
    except urllib.error.HTTPError as e:
        print(f"  上传失败 {name}: {e.code} {e.read().decode()[:200]}")
        return None

upload(zip_path, os.path.basename(zip_path), "application/zip")
upload(sha_path, os.path.basename(sha_path), "text/plain")

# 3. 验证
req = urllib.request.Request(
    f"https://api.github.com/repos/{repo}/releases/tags/{tag}",
    headers={"Authorization": f"token {TOK}", "Accept": "application/vnd.github+json"},
)
with urllib.request.urlopen(req, timeout=60) as resp:
    final = json.loads(resp.read().decode())

print()
print("=== 最终状态 ===")
print(f"tag:        {final['tag_name']}")
print(f"draft:      {final['draft']}")
print(f"prerelease: {final['prerelease']}")
for a in final.get("assets", []):
    print(f"asset:      {a['name']} ({a['size']} 字节)")
