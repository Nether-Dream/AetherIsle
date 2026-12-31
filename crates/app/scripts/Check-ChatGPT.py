# AetherIsle · ND-Astralan · 2027-01-01
"""离线试迁 ChatGPT ZIP。在新目录运行本机服务，重启后逐条核对，不连接模型。"""
import argparse
import base64
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import threading
import urllib.error
import urllib.request
import uuid
import zipfile
from collections import Counter
from contextlib import contextmanager
from pathlib import Path
from xml.etree import ElementTree

MIB = 1024 * 1024
FORMAT = "hermes-rust-session-v1"
PROFILES = "/api/personal/profiles"


class TrialError(Exception):
    """只包含预先写好的错误说明，不带用户内容。"""


def check(ok, reason):
    if not ok:
        raise TrialError(reason)


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()


def save(path, value):
    with path.open("x", encoding="utf-8") as f:
        json.dump(value, f, ensure_ascii=False, indent=2)


def sha_file(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def read_json(z, entry):
    check(z.getinfo(entry).file_size <= 128 * MIB, "单份 JSON 过大")
    return json.loads(z.read(entry).decode("utf-8-sig"))


def inventory(z):
    # 只读 ZIP，不展开用户目录，也不运行附件。读到每个条目末尾校验 CRC。
    names = set(z.namelist())
    check(len(names) == len(z.infolist()), "ZIP 中有重名条目")
    check(sum(i.file_size for i in z.infolist()) <= 8 * 1024 * MIB, "解压总量超过试迁限制")
    files = {}
    for item in z.infolist():
        with z.open(item) as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if re.fullmatch(r"file[-_][\w-]+\.dat", item.filename):
            files[item.filename[:-4]] = {"bytes": item.file_size, "sha256": digest}
    return files


def word_text(raw):
    # 只读取正文段落。原始字节另存，不把批注、宏或外部引用当正文。
    with zipfile.ZipFile(io.BytesIO(raw)) as word:
        key = "word/document.xml"
        check(word.getinfo(key).file_size <= 8 * MIB, "文档正文过大")
        xml = word.read(key).decode("utf-8-sig")
    check("<!DOCTYPE" not in xml and "<!ENTITY" not in xml, "文档含不支持的 XML 声明")
    doc = ElementTree.fromstring(xml)
    return "\n".join("".join(t.text or "" for t in p.iterfind(".//{*}t"))
                     for p in doc.iterfind(".//{*}p"))


def attachment(z, source, info):
    name = source.get("name") or ""
    ext = Path(name).suffix.lower()
    if not info:
        return None, "missing"
    if info["bytes"] > 9 * MIB // 4:
        return None, "size_limit"
    raw = z.read(source["id"] + ".dat")
    check(hashlib.sha256(raw).hexdigest() == info["sha256"], "附件读回不一致")
    data = base64.b64encode(raw).decode("ascii")
    mime = None
    if raw.startswith(b"\x89PNG\r\n\x1a\n"):
        mime = "image/png"
    elif raw.startswith(b"\xff\xd8\xff"):
        mime = "image/jpeg"
    elif raw.startswith(b"RIFF") and raw[8:12] == b"WEBP":
        mime = "image/webp"
    if mime:
        return dict(type="image", mime_type=mime, data=data), "image"
    if raw.startswith(b"%PDF-"):
        return dict(type="document", name=name, mime_type="application/pdf", data=data), "pdf"
    if ext in {".txt", ".md", ".docx", ".py", ".fcmacro"}:
        try:
            text = word_text(raw) if ext == ".docx" else raw.decode("utf-8-sig")
        except (UnicodeError, ElementTree.ParseError, TrialError, KeyError, zipfile.BadZipFile):
            return None, "parse_error"
        if "\x00" not in text:
            return dict(type="text", name=name, text=text, data=data), "text"
    return None, "reference"


def message(z, files, m, record):
    role = m["author"]["role"]
    body = m["content"]
    if role not in ("user", "assistant") or body.get("content_type") not in ("text", "multimodal_text"):
        return None
    # 一个图片指针和同 ID 的 metadata 附件指向同一文件，只导入一次。
    parts = body["parts"]
    refs = list((m.get("metadata") or {}).get("attachments") or [])
    for part in parts:
        if isinstance(part, str):
            continue
        check(isinstance(part, dict) and part.get("asset_pointer"), "存在未识别的多模态内容")
        file_id = part["asset_pointer"].split("://")[-1]
        if not any(a["id"] == file_id for a in refs):
            refs.append({"id": file_id})
    content = "".join(part for part in parts if isinstance(part, str))
    result = dict(role=role, content=content)
    if role == "assistant":
        result["tool_calls"] = []
    included = []
    encoded = extracted = 0
    for ref in refs:
        fid = ref["id"]
        info = files.get(fid)
        trace = {"id": fid, "expected": ref.get("size")}
        if info and ref.get("size") not in (None, info["bytes"]):
            trace["size_mismatch"] = True
        file, state = attachment(z, ref, info) if role == "user" else (None, "reference" if info else "missing")
        if file:
            n, t = len(file["data"]), len(file.get("text", "").encode())
            if len(included) >= 8 or encoded + n > 3 * MIB or extracted + t > 2 * MIB:
                state = "message_limit"
            else:
                trace["position"] = len(included)
                included.append(file)
                encoded += n
                extracted += t
        trace["state"] = state
        record.setdefault("attachments", []).append(trace)
    if included:
        result.update(role="user_rich", attachments=included)
    return result


def ancestry(mapping, leaf):
    order, seen = [], set()
    while leaf is not None:
        check(leaf in mapping and leaf not in seen, "分支有环或父节点缺失")
        seen.add(leaf)
        order.append(leaf)
        leaf = mapping[leaf]["parent"]
    return order[::-1]


def session(title, thread, leaf, ids, archived=False):
    return dict(title=(title or "未命名会话")[:120], thread=thread, leaf=leaf,
                nodes=ids, archived=bool(archived))


def conversations(z, index):
    # 不同会话可复用消息 ID。始终按 (会话, 节点) 寻址，旁支只复制自己的祖先链。
    batches = {"default": [], "GPT-旁支": [], "GPT-群聊": []}
    visible = {}
    shards = ["conversations.json"]
    if "export_manifest.json" in z.namelist():
        logical = read_json(z, "export_manifest.json").get("logical_files", {})
        shards = logical.get("conversations.json", {}).get("files", shards)
    check(isinstance(shards, list) and all(isinstance(s, str) for s in shards), "会话分片格式不符")
    for part in shards:
        for ordinal, c in enumerate(read_json(z, part)):
            cid = c.get("conversation_id") or c["id"]
            check(cid not in visible, "会话 ID 重复")
            mapping, active = c["mapping"], c["current_node"]
            tree = {"entry": part, "ordinal": ordinal, "current": active, "nodes": {},
                    "created": c.get("create_time"), "updated": c.get("update_time")}
            index["threads"][cid] = tree
            visible[cid] = {}
            for k, node in mapping.items():
                record = {"parent": node["parent"]}
                tree["nodes"][k] = record
                m = node.get("message")
                if m:
                    record.update(id=m["id"], created=m.get("create_time"), updated=m.get("update_time"),
                                  role=m["author"]["role"], kind=m["content"]["content_type"])
                    converted = message(z, index["files"], m, record)
                    if converted is not None:
                        visible[cid][k] = converted
            others = set(mapping) - {n["parent"] for n in mapping.values()} - {active}
            covered = set()
            for i, leaf in enumerate([active, *sorted(others)]):
                path = ancestry(mapping, leaf)
                covered.update(path)
                ids = [k for k in path if k in visible[cid]]
                title = c.get("title") or "未命名会话"
                if i:
                    batches["GPT-旁支"].append(session(f"{title[:100]} · 分支 {i}", cid, leaf, ids))
                else:
                    batches["default"].append(session(title, cid, leaf, ids, c.get("is_archived")))
            check(covered == set(mapping), "有节点无法追溯到会话路径")
    check(batches["default"], "没有个人会话")
    # 按原始更新时间从旧到新导入，让会话列表尽量保持原来的顺序。
    batches["default"].sort(key=lambda row: index["threads"][row["thread"]]["updated"] or 0)
    if "group_chats.json" in z.namelist():
        for i, group in enumerate(read_json(z, "group_chats.json")["chats"]):
            gid = group["id"]
            check(gid not in visible, "群聊 ID 冲突")
            trace = index["groups"][gid] = {"ordinal": i, "nodes": {}}
            rows = visible[gid] = {}
            for m in group["messages"]:
                key, role = m["id"], m["role"]
                check(key not in rows and role in ("user", "assistant"), "群聊消息 ID 或角色异常")
                trace["nodes"][key] = {"created": m.get("created_at"), "role": role,
                                       "references": [a.get("target_id") for a in m.get("attachments") or []]}
                rows[key] = dict(role=role, content=m["text"])
                if role == "assistant":
                    rows[key]["tool_calls"] = []
            batches["GPT-群聊"].append(session(group["name"], gid, None, list(rows)))
    return {name: rows for name, rows in batches.items() if rows}, visible


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise TrialError("拒绝转发试迁请求")


class LocalService:
    def __init__(self, port):
        self.url = f"http://127.0.0.1:{port}"
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
        self.current = self.call("/api/status")["personal"]["agent_id"]

    def call(self, path, body=None, raw=False):
        headers = {"Content-Type": "application/json"}
        if path != "/api/status":
            headers["x-aetherisle-profile"] = self.current
        request = urllib.request.Request(self.url + path, None if body is None else encode(body), headers)
        with self.opener.open(request, timeout=45) as response:
            data = response.read()
        return data if raw else json.loads(data)

    def use(self, name, create=False):
        if create and name != "default":
            self.call(PROFILES, {"action": "create", "name": name})
        profiles = self.call(PROFILES)
        target = next(p["id"] for p in profiles["profiles"] if p["name"] == name)
        if self.current != target:
            result = self.call(PROFILES, {"action": "use", "name": name, "id": target})
            check(result["current"] == target, "目标档案切换失败")
            self.current = target
        check(self.call(PROFILES)["current"] == target, "当前档案不符")


@contextmanager
def service(executable, home):
    # 只启动新数据目录的临时环回服务，不读取现有档案，不继承模型密钥、代理、插件变量。
    keep = {"PATH", "SYSTEMROOT", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "COMSPEC",
            "WINDIR", "PATHEXT", "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMDATA", "SYSTEMDRIVE"}
    env = {k: v for k, v in os.environ.items() if k.upper() in keep}
    env.update(TEMP=str(home.parent), TMP=str(home.parent), TOKIO_WORKER_THREADS="1")
    cmd = [str(executable), "--portable", "--home", str(home), "web", "--desktop-stdio", "--port", "0"]
    with subprocess.Popen(cmd, cwd=home, env=env, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
        timer = threading.Timer(25, child.kill)
        timer.start()
        try:
            port = child.stdout.readline(16).strip()
            timer.cancel()
            check(port.isdigit() and 0 < int(port) <= 65535, "本机服务未就绪")
            yield LocalService(int(port))
        finally:
            timer.cancel()
            child.stdin.close()
            try:
                child.wait(timeout=20)
            except subprocess.TimeoutExpired:
                child.kill()
                raise


def messages(row, visible):
    return [visible[row["thread"]][k] for k in row["nodes"]]


def import_all(client, batches, visible):
    for name, rows in batches.items():
        client.use(name, create=True)
        check(not client.call("/api/sessions")["sessions"], "试迁目标已有数据")
        for row in rows:
            items = messages(row, visible)
            body = encode(items)
            check(len(body) <= 64 * MIB, "会话超过导入限制")
            row["sha256"] = hashlib.sha256(body).hexdigest()
            archive = dict(format=FORMAT, session=dict(title=row["title"]), messages=items)
            result = client.call("/api/sessions/import", {"archive": archive})
            sid = row["session"] = str(uuid.UUID(result["id"]))
            if row["archived"]:
                client.call(f"/api/sessions/{sid}/archive", {"archived": True})
        print(f"{name} 已导入 {len(rows)}", flush=True)
    client.use("default")


def verify_all(client, batches, visible, index, output):
    for name, rows in batches.items():
        client.use(name)
        listing = client.call("/api/sessions")
        check({s["id"] for s in listing["sessions"]} == {r["session"] for r in rows}, "会话集合不符")
        check(set(listing["archived"]) == {r["session"] for r in rows if r["archived"]}, "归档状态不符")
        for i, row in enumerate(rows, 1):
            sid = row["session"]
            raw = client.call(f"/api/sessions/{sid}/export?format=json&redact=false", raw=True)
            if name == "default":
                # 旁支已经在独立档案内，重复的大段共同前缀无需再占一份磁盘。
                path = output / f"{i:03}.json"
                with path.open("xb") as f:
                    f.write(raw)
                row["export"] = path.name
                check(path.read_bytes() == raw, "JSON 文件读回不符")
            doc = json.loads(raw)
            check(doc["format"] == FORMAT and doc["session"]["id"] == sid, "会话格式或标识不符")
            check(doc["session"]["title"] == row["title"], "导出标题不符")
            check(doc["messages"] == messages(row, visible), "消息原文、顺序或附件不一致")
            if name != "GPT-群聊":
                nodes = index["threads"][row["thread"]]["nodes"]
                for key, item in zip(row["nodes"], doc["messages"], strict=True):
                    for ref in nodes[key].get("attachments", []):
                        if "position" in ref:
                            data = item["attachments"][ref["position"]]["data"]
                            sha = hashlib.sha256(base64.b64decode(data, validate=True)).hexdigest()
                            check(sha == index["files"][ref["id"]]["sha256"], "原包与导出附件不一致")
        print(f"{name} 重启读回核对通过 {len(rows)}", flush=True)
    client.use("default")


def file_library(z, index):
    # 文件库还包含生成文件。它们没有直接出现在消息正文中，单列溯源，不伪造成用户附件。
    if "library_files.json" not in z.namelist():
        return
    candidates = {}
    for i, entry in enumerate(read_json(z, "library_files.json")):
        identity = entry["id"]
        lid = identity["id"] if isinstance(identity, dict) else identity
        if lid.startswith("libfile_"):
            candidates.setdefault(lid[8:], []).append(i)
        index["library"].append(dict(id=lid, file=entry.get("file_id"), ordinal=i,
                                     thread=entry.get("origination_thread_id"),
                                     message=entry.get("origination_message_id")))
    for group in index["groups"].values():
        for row in group["nodes"].values():
            for ref in row["references"]:
                if ref and ref.startswith("CalpicoFile_") and ref[12:] in candidates:
                    row.setdefault("unconfirmed_library_candidates", {})[ref] = candidates[ref[12:]]


def report(index, visible):
    batches, threads = index["profiles"], index["threads"]
    primary = batches["default"]
    unique = sum(len(visible[t]) for t in threads)
    active = sum(len(row["nodes"]) for row in primary)
    refs = [a for t in threads.values() for n in t["nodes"].values() for a in n.get("attachments", [])]
    group_nodes = [n for g in index["groups"].values() for n in g["nodes"].values()]
    return dict(verified=True, archive_sha256=index["archive_sha256"],
                profiles={k: len(v) for k, v in batches.items()},
                archived=sum(row["archived"] for row in primary),
                main_messages=active, additional_visible_messages=unique - active,
                group_messages=len(group_nodes), group_references=sum(len(n["references"]) for n in group_nodes),
                source_node_types=Counter(n["kind"] for t in threads.values() for n in t["nodes"].values() if "kind" in n),
                personal_attachments=Counter(a["state"] for a in refs),
                attachment_size_mismatches=sum("size_mismatch" in a for a in refs),
                library_records=len(index["library"]), dat_files=len(index["files"]))


def run(archive, executable, root):
    check(all(not str(p).startswith(("\\\\", "//")) for p in (archive, executable, root)), "仅支持本机路径")
    check(executable.is_file() and archive.is_file(), "找不到本机程序或 ZIP")
    check(not root.exists(), "必须选择尚不存在的本地输出目录")
    index = {"version": 1, "archive_sha256": sha_file(archive), "threads": {}, "groups": {}, "library": []}
    with zipfile.ZipFile(archive, "r") as z:
        index["files"] = inventory(z)
        batches, visible = conversations(z, index)
        file_library(z, index)
    root.mkdir()
    home, output = root / "AetherIsle", root / "exports"
    (home / "config").mkdir(parents=True)
    (home / "profiles/default").mkdir(parents=True)
    output.mkdir()
    with service(executable, home) as client:
        import_all(client, batches, visible)
    with service(executable, home) as client:
        verify_all(client, batches, visible, index, output)
    check(sha_file(archive) == index["archive_sha256"], "原包已变化，结果不可作为已校验的迁移")
    # 索引只记录引用。原始标题、内容、其他元数据仍可按 ZIP 条目和节点定位。
    for rows in batches.values():
        for row in rows:
            del row["title"]
    index["profiles"] = batches
    save(root / "migration.json", index)
    check(json.loads((root / "migration.json").read_bytes()) == index, "索引读回失败")
    result = report(index, visible)
    save(root / "report.json", result)
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path, help="原始 ChatGPT ZIP")
    parser.add_argument("--executable", required=True, type=Path, help="可信的本机 AetherIsle.exe")
    parser.add_argument("--destination", required=True, type=Path, help="全新的本地目录，包含未脱敏数据")
    args = parser.parse_args()
    try:
        run(args.archive.resolve(), args.executable.resolve(), args.destination.resolve())
    except Exception as exc:
        # 服务错误、ZIP 内文件名、消息正文等不应出现在终端或自动化日志中。
        detail = f"HTTP {exc.code}" if isinstance(exc, urllib.error.HTTPError) else type(exc).__name__
        if isinstance(exc, TrialError):
            detail = str(exc)
        sys.exit(f"试迁未完成（{detail}），请保留原件，勿使用未通过校验的副本。")
