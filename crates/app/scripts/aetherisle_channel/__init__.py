# AetherIsle · ND-Astralan · 2027-01-01
"""可选的 Hermes 网关插件，仅使用已有的私聊连接。"""
import asyncio
import hashlib
import json
import logging
import secrets
import threading
import time
import uuid
from pathlib import Path

from .bridge import PLATFORMS, PHASES, STATES, _valid_id, forward, hermes_event, receive


def _route(platform, user, chat, chat_type, thread, profile):
    return (platform, str(user or ""), str(chat or ""), chat_type, thread or "", profile or "")


def _render(result):
    if "error" in result:
        return result["error"]
    if "received" in result:
        return ("任务已放入工作台，尚未执行。\n查询进度请发送\n"
                "/aetherisle status " + result["received"])
    if "status" not in result:
        return "请使用 /aetherisle task 内容 或 /aetherisle status 任务编号"
    label = STATES[result["status"]]
    if "progress" not in result:
        return label
    item = result["progress"]
    title = PHASES[item["phase"]]
    if result["status"] != "pending":
        title += " · " + label
    return title + ("\n" + item["note"] if item["note"] else "")


class Channel:
    def __init__(self, config):
        if ("port_file" in config) == ("port" in config):
            raise ValueError("请选择端口文件或固定端口")
        if "port_file" in config:
            self.port = Path(config["port_file"])
            if not self.port.is_absolute():
                raise ValueError("请指定端口文件的绝对路径")
        else:
            self.port = config["port"]
            if type(self.port) is not int or not 0 < self.port < 65536:
                raise ValueError("请检查本机服务端口")
        self.profile = uuid.UUID(config["profile"])
        self.bindings = {}
        self.social = {}
        self.pending = {}
        self.tickets = {}
        self.lock = threading.Lock()
        if not self.profile.int:
            raise ValueError("请检查 AetherIsle 的本机端口与档案 UUID")
        for entry in config["bindings"]:
            channel, owner, instance = entry["channel"], entry["owner"], entry["instance"]
            profile = entry.get("hermes_profile", "")
            if (channel not in PLATFORMS or not _valid_id(owner) or not _valid_id(instance)
                    or not isinstance(profile, str) or profile.strip() != profile):
                raise ValueError("请检查渠道、机器人实例、私聊用户和 Hermes 档案")
            route = _route(PLATFORMS[channel], owner, owner, "dm", "", profile)
            if route in self.bindings or route in self.social:
                raise ValueError("同一来源私聊不能同时绑定多个机器人实例")
            # 旧绑定只接任务。新加的社交联系人默认没有投递任务的权限。
            social = entry.get("social", False)
            tasks = entry.get("tasks", not social)
            if type(tasks) is not bool or type(social) is not bool or not (tasks or social):
                raise ValueError("每条绑定至少启用社交收件或任务指令之一")
            if social:
                self.social[route] = (channel, owner, instance)
            if tasks:
                self.bindings[route] = (channel, owner, instance)
        if not self.bindings and not self.social:
            raise ValueError("请至少配置一条私聊绑定")

    def prepare(self, *, event, **_):
        # 此时网关尚未鉴权。只暂存核对过的原件，绝不在这里请求本机服务或发送回复。
        text = getattr(event, "text", None)
        if not isinstance(text, str) or not text.strip():
            return None
        if getattr(event, "internal", True) or not getattr(event, "allow_gateway_control", False):
            return None
        source = getattr(event, "source", None)
        platform = getattr(getattr(source, "platform", None), "value", None)
        route = _route(platform, getattr(source, "user_id", ""), getattr(source, "chat_id", ""),
                       getattr(source, "chat_type", ""), getattr(source, "thread_id", ""),
                       getattr(source, "profile", ""))
        if not text.lstrip().startswith("/"):
            if route in self.social and len(text) <= 65536:
                channel, owner, _instance = self.social[route]
                raw = hermes_event(channel, owner, event)
                if "error" not in raw:
                    # 鉴权前只暂存摘要，避免把附件转写、拼接引用或其他插件的改写当成原文。
                    now = time.monotonic()
                    with self.lock:
                        self.pending = {k: v for k, v in self.pending.items() if v[0] > now}
                        if len(self.pending) < 256:
                            self.pending[route, raw["id"]] = (now + 30, hashlib.sha256(text.encode()).digest())
            return None
        if text.strip().split(maxsplit=1)[:1] != ["/aetherisle"]:
            return None
        reject = {"action": "rewrite", "text": "/aetherisle invalid"}
        if route not in self.bindings or len(text) > 66000:
            return reject
        channel, owner, _instance = self.bindings[route]
        event_data = hermes_event(channel, owner, event)
        if "error" in event_data:
            return reject
        ticket = secrets.token_hex(16)
        now = time.monotonic()
        with self.lock:
            self.tickets = {key: row for key, row in self.tickets.items() if row[0] > now}
            if len(self.tickets) >= 32:
                return {"action": "rewrite", "text": "/aetherisle busy"}
            self.tickets[ticket] = (now + 30, route, event_data)
        return {"action": "rewrite", "text": "/aetherisle " + ticket}

    async def admitted(self, *, platform, source, message_id, text, **_):
        # 此钩子只在 Hermes 通过鉴权之后触发。旁路收件，不接管原网关回复。
        if not isinstance(source, dict) or platform != source.get("platform") or not isinstance(text, str):
            return
        route = _route(platform, source.get("user_id"), source.get("chat_id"), source.get("chat_type"),
                       source.get("thread_id"), source.get("profile"))
        with self.lock:
            staged = self.pending.pop((route, str(message_id)), None)
        if not staged or staged[0] <= time.monotonic() or staged[1] != hashlib.sha256(text.encode()).digest():
            return
        channel, owner, instance = self.social[route]
        event = dict(id=str(message_id), private=True, sender=owner, text=text, display_name=source.get("user_name"))
        result = await asyncio.to_thread(receive, self.port, self.profile, channel, owner, event, instance=instance)
        if "error" in result:
            logging.getLogger(__name__).warning("AetherIsle 社交收件失败：%s", result["error"])

    def handle(self, args):
        # 注册命令经 Hermes 的用户授权和命令权限检查后才执行，线程池会携带原会话的上下文。
        from gateway.session_context import get_session_env
        route = _route(*(get_session_env("HERMES_SESSION_" + key) for key in
                         ("PLATFORM", "USER_ID", "CHAT_ID", "CHAT_TYPE", "THREAD_ID", "PROFILE")))
        if args == "busy":
            return "私聊任务繁忙，请稍后重试。"
        with self.lock:
            row = self.tickets.pop(args, None)
        if not row or row[0] <= time.monotonic() or route != row[1]:
            return "请由已绑定用户直接发送纯文本私聊指令，勿引用、转发或附带文件。"
        channel, owner, instance = self.bindings[route]
        return _render(forward(self.port, self.profile, channel, owner, row[2], instance=instance))


def register(ctx):
    config = json.loads(Path(__file__).with_name("config.json").read_text(encoding="utf-8-sig"))
    channel = Channel(config)
    entry = ctx.register_command("aetherisle", channel.handle, description="发布工作台任务或查询进度",
                                 args_hint="task 内容 | status 任务编号")
    if entry is None:
        raise RuntimeError("无法注册 /aetherisle，请检查命令冲突")
    ctx.register_hook("pre_gateway_dispatch", channel.prepare)
    if channel.social:
        ctx.register_hook("post_gateway_admission", channel.admitted)
