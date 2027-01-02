# AetherIsle · ND-Astralan · 2027-01-01
"""不用网关账号、端口或模型即可验证的私聊契约。"""
import asyncio
import json
import sys
import unittest
import uuid
from pathlib import Path
from types import SimpleNamespace as Record
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from aetherisle_channel import Channel, bridge


class ChannelTests(unittest.TestCase):
    def setUp(self):
        self.profile = uuid.uuid4()
        self.command = "/aetherisle task 检查传感器"
        self.raw = dict(id="11", author=dict(user_openid="A"), content=self.command)
        self.event = Record(source=Record(platform=Record(value="qqbot"), chat_type="dm", user_id="A", chat_id="A"),
                            message_id="11", message_type=Record(value="text"), text=self.command,
                            internal=False, allow_gateway_control=True, raw_message=self.raw)
        self.packet = dict(sender="A", text=self.command, id="11", private=True)
        self.adapter = Channel(dict(profile=str(self.profile), port=8765,
                                    bindings=[dict(channel="qq", owner="A", instance="device1")]))

    def send(self, instance="device1", **changes):
        return bridge.forward(8765, self.profile, "qq", "A", dict(self.packet, **changes), instance=instance)

    def test_before_admission_never_delivers(self):
        with patch.object(bridge, "_post") as post:
            value = self.adapter.prepare(event=self.event)
            self.assertEqual(value["action"], "rewrite")
            self.assertNotIn("检查传感器", value["text"])
            self.event.text = "/status"
            self.assertIsNone(self.adapter.prepare(event=self.event))
            post.assert_not_called()

    def test_social_needs_explicit_binding_and_matching_admission(self):
        adapter = Channel(dict(profile=str(self.profile), port=8765,
                               bindings=[dict(channel="qq", owner=s, instance="device1", social=True) for s in ("A", "B")]))
        self.assertFalse(adapter.bindings)
        source = dict(platform="qqbot", user_id="A", chat_id="A", chat_type="dm", user_name="同名")
        self.event.text = self.raw["content"] = "提到默认工作区"
        def admit(target, sender, text):
            return asyncio.run(target.admitted(platform="qqbot", source=dict(source, user_id=sender, chat_id=sender),
                                               message_id=11, text=text))
        with patch.object(bridge, "_post", return_value={}) as post:
            self.adapter.prepare(event=self.event)
            admit(self.adapter, "A", self.event.text)
            adapter.prepare(event=self.event)
            admit(adapter, "A", "改写")
            adapter.prepare(event=self.event)
            admit(adapter, "B", self.event.text)
            post.assert_not_called()
            self.assertIsNone(admit(adapter, "A", self.event.text))
            admit(adapter, "A", self.event.text)
            post.assert_called_once()
            self.assertTrue(post.call_args.kwargs["social"])
            self.assertEqual(post.call_args.args[2], dict(channel="qq", instance="device1", sender="A",
                             message_id="11", display_name="同名", text=self.event.text))

    def test_social_transport_supports_new_channels_without_task_fields(self):
        hello = dict(profile=str(self.profile), protocol="AetherIsle.tasks.v1")
        with patch.object(bridge.http.client, "HTTPConnection") as factory:
            conn = factory.return_value
            conn.getresponse.side_effect = [Record(status=200, read=lambda n: json.dumps(hello).encode()),
                                            Record(status=200, read=lambda n: json.dumps(dict(id=str(uuid.uuid4()))).encode())]
            event = dict(self.packet, text="来信", workspace_id="ignored")
            self.assertIn("received", bridge.receive(8765, self.profile, "example", "A", event, instance="bot"))
            self.assertEqual(conn.request.call_args.args[:2], ("POST", "/api/personal/social/messages"))
            self.assertNotIn("workspace_id", json.loads(conn.request.call_args.args[2]))

    def test_non_user_events_cannot_create_tasks(self):
        with patch.object(bridge, "_post") as post:
            for patch_data in [dict(internal=True), dict(allow_gateway_control=False),
                               dict(raw_message=dict(self.raw, attachments=["voice"])),
                               dict(text=self.command + " 额外拼接"),
                               dict(source=Record(**vars(self.event.source), thread_id="other"))]:
                with patch.multiple(self.event, **patch_data):
                    result = bridge.from_hermes(8765, self.profile, "qq", "A", self.event, instance="device1")
                    self.assertIn("error", result)
            self.assertIn("error", self.send(text="/status bad-id"))
            self.assertIn("error", self.send(sender="guest"))
            self.assertIn("error", self.send(private=False))
            post.assert_not_called()

    def test_dedup_scope_and_transport_errors(self):
        with patch.object(bridge, "_post", side_effect=TimeoutError) as post:
            self.assertIn("投递结果未知", self.send()["error"])
            first = post.call_args.args[2]
            self.send()
            self.assertEqual(first, post.call_args.args[2])
            self.send(instance="other")
            self.assertNotEqual(first["binding"], post.call_args.args[2]["binding"])
            self.assertNotEqual(first["request_id"], post.call_args.args[2]["request_id"])

    def test_stale_endpoint_rejects_before_post(self):
        with patch.object(bridge.http.client, "HTTPConnection") as factory:
            connection = factory.return_value
            connection.getresponse.return_value = Record(status=200, read=lambda n: b'{"protocol":"unknown"}')
            self.assertIn("error", self.send())
            connection.request.assert_called_once()
            self.assertEqual(connection.request.call_args.args[0], "GET")
            connection.close.assert_called_once()

    def test_reply_contains_only_requested_task_and_manual_report(self):
        task = str(uuid.uuid4())
        hello = dict(profile=str(self.profile), protocol="AetherIsle.tasks.v1")
        reply = dict(id=task, status="completed", archived=False, title="私密",
                     progress=dict(phase="working", note="下一步检查", other="私密"))
        with patch.object(bridge.http.client, "HTTPConnection") as factory:
            conn = factory.return_value
            conn.getresponse.side_effect = [
                Record(status=200, read=lambda n: json.dumps(hello).encode()),
                Record(status=200, read=lambda n: json.dumps(reply).encode())]
            result = self.send(text="/aetherisle status " + task)
            self.assertEqual(result, dict(id=task, status="completed", progress=dict(phase="working", note="下一步检查")))
            self.assertEqual(conn.request.call_args.args[:2], ("POST", "/api/personal/tasks/receipt"))


if __name__ == "__main__":
    unittest.main()
