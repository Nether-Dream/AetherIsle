# AetherIsle · ND-Astralan · 2027-01-01
"""可信的本机渠道插件示例。只处理已认证的私聊事件，标准输入输出各一条 JSON。"""
import argparse
import http.client
import json
import sys
import uuid


def forward(port, profile, channel, owner, event):
    # sender、private、id 由渠道 SDK 填入。不得把用户发来的 JSON 当作事件信封。
    if not owner or event.get("private") is not True or event.get("sender") != owner:
        return {"error": "只接受已绑定用户的私聊"}
    command = event.get("text", "")
    key = event.get("id")
    if not isinstance(command, str) or not isinstance(key, str) or not key.strip():
        return {"error": "缺少消息文本或消息编号"}
    if command.startswith("/task ") and command[6:].strip():
        text = command[6:].strip()
        # 同一档案、渠道、发送人和消息 ID 重试时，复用同一个投递编号。
        request_id = uuid.uuid5(profile, json.dumps([channel, owner, key]))
        data = dict(channel=channel, request_id=str(request_id), text=text, title=text.splitlines()[0][:48])
        body = json.dumps(data, ensure_ascii=False).encode("utf-8")
    elif command.startswith("/status "):
        task_id = str(uuid.UUID(command[8:].strip()))
        body = None
    else:
        return {"ignored": True}

    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
    try:
        conn.request("GET" if body is None else "POST", "/api/personal/tasks", body,
                     {"Content-Type": "application/json", "x-aetherisle-profile": str(profile)})
        response = conn.getresponse()
        if response.status != 200:
            return {"error": "投递或查询失败", "http": response.status}
        reply = json.loads(response.read())
    finally:
        conn.close()
    if body is not None:
        return {"received": str(uuid.UUID(reply["id"]))}
    # 只返回指定回执的状态，不透传本机任务列表、标题或会话正文。
    for row in reply["tasks"]:
        if row["id"] == task_id and row["channel"] == channel:
            status = "archived" if row["archived"] else "running" if task_id in reply["active"] else row["status"]
            return {"id": task_id, "status": status}
    return {"error": "没有对应的任务"}


def from_hermes(port, profile, channel, owner, event):
    """接收 Hermes 已通过来源检查的 MessageEvent。返回值交回原适配器，不主动发送。"""
    source = event.source
    expected = {"qq": "qqbot", "telegram": "telegram"}.get(channel)
    if not expected or source.platform.value != expected:
        return {"error": "事件与绑定渠道不一致"}
    # 仅支持一对一私聊。与网关自己的准入检查叠加，缺字段时不降级到跨用户共用会话。
    if (source.chat_type != "dm" or source.thread_id or not source.user_id
            or str(source.user_id) != owner or str(source.chat_id) != owner):
        return {"error": "私聊窗口与绑定用户不一致"}
    if getattr(event, "media_urls", None):
        return {"error": "当前只接收纯文本任务，请勿附带文件"}
    if not event.message_id:
        return {"error": "渠道消息缺少原始编号"}
    data = dict(sender=owner, private=True, id=str(event.message_id), text=event.text)
    return forward(port, profile, channel, owner, data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True, type=int)
    parser.add_argument("--profile", required=True, type=uuid.UUID)
    parser.add_argument("--owner", required=True)
    parser.add_argument("--channel", required=True, choices=["qq", "telegram"])
    args = parser.parse_args()
    try:
        incoming = json.loads(sys.stdin.buffer.read(131073))
        if not isinstance(incoming, dict):
            raise ValueError("需要一条事件")
        result = forward(args.port, args.profile, args.channel, args.owner, incoming)
    except (ValueError, KeyError, TypeError, AttributeError, http.client.HTTPException, OSError) as exc:
        result = {"error": "事件格式或本机通信异常", "reason": type(exc).__name__}
    print(json.dumps(result, ensure_ascii=True))
    sys.exit(1 if "error" in result else 0)
