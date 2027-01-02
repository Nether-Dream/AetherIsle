# AetherIsle · ND-Astralan · 2027-01-01
"""只连接本机的可信适配层。聊天内容不能指定档案、用户、端口、工具或执行权限。"""
import argparse
import hashlib
import http.client
import json
from pathlib import Path
import sys
import uuid


PLATFORMS = {"qq": "qqbot", "telegram": "telegram"}
STATES = {"pending": "待开始", "running": "运行中", "completed": "本轮已回复",
          "cancelled": "已停止", "failed": "本轮失败", "interrupted": "已中断",
          "archived": "已归档"}
PHASES = {"working": "进行中", "blocked": "待处理", "done": "已完成", "pending": "待开始"}


def _encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def _valid_id(value):
    return isinstance(value, str) and 0 < len(value) <= 256 and value.strip() == value


def _endpoint(endpoint):
    if not isinstance(endpoint, Path):
        return endpoint, None
    with endpoint.open("rb") as stream:
        data = json.loads(stream.read(1025))
    if data["protocol"] != "AetherIsle.tasks.v1" or not data["port"]:
        raise ValueError("未开启端口同步")
    return data["port"], str(uuid.UUID(data["process"]))


def _post(port, profile, data, receipt, process, *, social=False):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
    try:
        # 先检查档案与进程标识，端口变更时不给其他服务发送正文。
        headers = {"Content-Type": "application/json", "x-aetherisle-profile": str(profile)}
        conn.request("GET", "/api/personal/tasks/connection", headers=headers)
        hello = conn.getresponse()
        hello_body = hello.read(16385)
        if hello.status == 409:
            return {"error": "当前启用的档案与渠道绑定不符", "http": hello.status}
        if hello.status != 200 or len(hello_body) > 16384:
            return {"error": "请检查 AetherIsle 版本和端口同步配置", "http": hello.status}
        meta = json.loads(hello_body)
        if (meta["protocol"] != "AetherIsle.tasks.v1" or meta["profile"] != str(profile)
                or (process and (meta["process"] != process or meta["enabled"] is not True))):
            return {"error": "服务端口或档案已更换，请重新读取配置"}
        path = "/api/personal/social/messages" if social else "/api/personal/tasks" + ("/receipt" if receipt else "")
        conn.request("POST", path, _encode(data), headers)
        response = conn.getresponse()
        raw = response.read(16385)
        if response.status != 200:
            error = "本机服务拒绝请求"
            if response.status == 404:
                error = "服务版本不支持社交收件" if social else "没有匹配本次私聊的任务，或服务版本不支持查询"
            elif response.status == 409:
                if "档案已切换".encode() in raw:
                    error = "当前启用的档案与渠道绑定不符"
                elif "同一投递编号".encode() in raw or "同一消息编号".encode() in raw:
                    error = "同一消息编号已有不同内容，请检查原消息"
                else:
                    error = "服务繁忙或档案状态已变更"
            elif response.status >= 500:
                error = "进度暂时不可用" if receipt else "投递结果未知，请按原事件编号重试"
            return {"error": error, "http": response.status}
        if len(raw) > 16384:
            raise ValueError("回执过长")
        reply = json.loads(raw)
        task = str(uuid.UUID(reply["id"]))
        if not receipt:
            return {"received": task}
        if (task != data["id"] or reply["status"] not in STATES
                or type(reply["archived"]) is not bool):
            raise ValueError("回执与查询不符")
        # 严格按白名单返回。即便新服务以后增加字段，也不会透传历史、工具参数或标题。
        result = {"id": task, "status": "archived" if reply["archived"] else reply["status"]}
        latest = reply["progress"]
        if latest is not None:
            phase, note = latest["phase"], latest["note"]
            if phase not in PHASES or not isinstance(note, str) or len(note) > 1024:
                raise ValueError("无效的进度记录")
            result["progress"] = {"phase": phase, "note": note}
        return result
    finally:
        conn.close()


def receive(port, profile, channel, owner, event, *, instance):
    """通用私聊收件接口。渠道插件在鉴权后提供稳定的发送人、事件编号和原文。"""
    if (not isinstance(profile, uuid.UUID) or not profile.int or not _valid_id(channel)
            or not _valid_id(instance) or not _valid_id(owner) or not isinstance(event, dict)
            or event.get("sender") != owner or event.get("private") is not True
            or not _valid_id(event.get("id")) or not isinstance(event.get("text"), str)
            or not event["text"].strip() or event["text"].lstrip().startswith("/")):
        return {"error": "需要已授权的普通私聊原文和消息编号"}
    data = dict(channel=channel, instance=instance, sender=owner, message_id=event["id"], text=event["text"])
    label = event.get("display_name")
    if _valid_id(label) and len(label) <= 60 and label.isprintable():
        data["display_name"] = label
    try:
        port, process = _endpoint(port)
        if type(port) is not int or not 0 < port < 65536:
            return {"error": "请检查本机服务端口"}
        return _post(port, profile, data, False, process, social=True)
    except (KeyError, ValueError, TypeError, AttributeError, OSError, RecursionError, http.client.HTTPException) as exc:
        return {"error": "社交收件结果未知，请核对连接并按原消息编号重试", "reason": type(exc).__name__}


def forward(port, profile, channel, owner, event, *, instance):
    """标准化事件必须来自受信任的渠道 SDK，instance 是配置中的稳定机器人标识。"""
    try:
        port, process = _endpoint(port)
    except (KeyError, ValueError, TypeError, AttributeError, OSError, RecursionError) as exc:
        return {"error": "无法读取任务端口，请在工作台开启端口同步", "reason": type(exc).__name__}
    if (type(port) is not int or not 0 < port < 65536 or not isinstance(profile, uuid.UUID)
            or not profile.int or not _valid_id(channel) or channel not in PLATFORMS
            or not _valid_id(owner) or not _valid_id(instance)):
        return {"error": "请检查渠道实例、授权用户、端口和档案编号"}
    if (not isinstance(event, dict) or event.get("private") is not True
            or event.get("sender") != owner or event.get("internal", False) is not False
            or event.get("allow_gateway_control", True) is not True):
        return {"error": "只接受已绑定用户的直接私聊"}
    if any(event.get(key) for key in ("media_urls", "attachments", "thread_id", "media_types")):
        return {"error": "仅接受纯文本私聊"}
    message_id, raw = event.get("id"), event.get("text")
    if not _valid_id(message_id) or not isinstance(raw, str):
        return {"error": "缺少消息文本或消息编号"}
    parts = raw.strip().split(maxsplit=1)
    if not parts:
        return {"ignored": True}
    name = parts[0].lower()
    if name == "/aetherisle":
        parts = parts[1].split(maxsplit=1) if len(parts) == 2 else []
        name = parts[0].lower() if parts else ""
        if name not in ("task", "status"):
            return {"error": "请使用 /aetherisle task 内容 或 /aetherisle status 任务编号"}
        name = "/" + name
    if name not in ("/task", "/taskstatus", "/status"):
        return {"ignored": True}
    arg = parts[1].strip() if len(parts) > 1 else ""
    receipt = name != "/task"
    try:
        # 这只是避免不同用户、实例串单的归属标识，不替代网关鉴权。
        binding = hashlib.sha256(_encode(["work-v1", str(profile), channel, instance, owner])).hexdigest()
        data = {"channel": channel, "binding": binding}
        if receipt:
            data["id"] = str(uuid.UUID(arg))
        else:
            if not arg or len(arg.encode("utf-8")) > 65536:
                return {"error": "任务内容不能为空，且不能超过 64 KiB"}
            data.update(request_id=str(uuid.uuid5(profile, binding + ":" + message_id)),
                        title=arg.splitlines()[0][:48], text=arg)
    except (ValueError, UnicodeError):
        return {"error": "请填写有效的任务编号" if receipt else "请检查任务内容编码"}
    try:
        return _post(port, profile, data, receipt, process)
    except (ValueError, TypeError, KeyError, AttributeError, RecursionError, OSError, http.client.HTTPException) as exc:
        return {"error": "查询失败，请检查本机服务后重试" if receipt else "投递结果未知，请用原事件编号重试",
                "reason": type(exc).__name__}


def hermes_event(channel, owner, event):
    """校验 Hermes 的 MessageEvent 以及平台原件，拒绝语音转写、引用拼接和合成事件。"""
    source = getattr(event, "source", None)
    platform = getattr(getattr(source, "platform", None), "value", None)
    if channel not in PLATFORMS or platform != PLATFORMS[channel]:
        return {"error": "事件与绑定渠道不一致"}
    if (getattr(event, "internal", None) is not False or getattr(event, "allow_gateway_control", None) is not True
            or getattr(source, "is_bot", False) or getattr(source, "chat_type", None) != "dm"
            or getattr(source, "thread_id", None) or not _valid_id(owner)
            or str(getattr(source, "user_id", "") or "") != owner
            or str(getattr(source, "chat_id", "") or "") != owner):
        return {"error": "只接受已绑定用户的直接私聊"}
    if (getattr(getattr(event, "message_type", None), "value", None) not in ("text", "command")
            or any(getattr(event, key, None) for key in
                   ("media_urls", "media_types", "reply_to_message_id", "reply_to_text", "prompt_response"))):
        return {"error": "请单独发送纯文本任务，不要引用或附带文件"}
    raw = getattr(event, "raw_message", None)
    mid, command = str(getattr(event, "message_id", "") or ""), getattr(event, "text", None)
    if not _valid_id(mid) or not isinstance(command, str):
        return {"error": "缺少原始消息编号或文本"}
    if channel == "qq":
        if (not isinstance(raw, dict) or raw.get("attachments") or raw.get("message_reference")
                or raw.get("message_type") in (103, "103") or not isinstance(raw.get("author"), dict)
                or raw["author"].get("user_openid") != owner or str(raw.get("id", "")) != mid):
            return {"error": "仅接受 QQ 机器人原始纯文本私聊"}
        original = raw.get("content")
    else:
        author, chat = getattr(raw, "from_user", None), getattr(raw, "chat", None)
        if (getattr(author, "is_bot", True) or str(getattr(author, "id", "")) != owner
                or getattr(chat, "type", None) != "private" or str(getattr(chat, "id", "")) != owner
                or str(getattr(raw, "message_id", "")) != mid or getattr(raw, "forward_origin", None)
                or getattr(raw, "reply_to_message", None) or getattr(raw, "via_bot", None)
                or getattr(raw, "edit_date", None) or getattr(raw, "effective_attachment", None)):
            return {"error": "仅接受 Telegram 原始纯文本私聊"}
        original = getattr(raw, "text", None)
    if not isinstance(original, str) or original.strip() != command.strip():
        return {"error": "请直接发送原始文本，不要拼接引用或附件"}
    return {"id": mid, "sender": owner, "private": True, "text": original.strip()}


def from_hermes(port, profile, channel, owner, event, *, instance):
    """供已有网关授权完成后的本机调用方使用，不主动发消息。"""
    incoming = hermes_event(channel, owner, event)
    if "error" in incoming:
        return incoming
    return forward(port, profile, channel, owner, incoming, instance=instance)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    link = parser.add_mutually_exclusive_group(required=True)
    link.add_argument("--port", type=int)
    link.add_argument("--port-file", type=Path)
    parser.add_argument("--profile", required=True, type=uuid.UUID)
    parser.add_argument("--owner", required=True)
    parser.add_argument("--channel", required=True, choices=PLATFORMS)
    parser.add_argument("--instance", required=True)
    args = parser.parse_args()
    try:
        raw = sys.stdin.buffer.read(262145)
        if len(raw) > 262144:
            raise ValueError("事件过长")
        result = forward(args.port_file or args.port, args.profile, args.channel, args.owner,
                         json.loads(raw), instance=args.instance)
    except (ValueError, RecursionError) as exc:
        result = {"error": "事件格式或长度错误", "reason": type(exc).__name__}
    print(json.dumps(result, ensure_ascii=True))
    return 1 if "error" in result else 0
