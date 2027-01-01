# AetherIsle · ND-Astralan · 2027-01-01
"""标准输入输出各一条 JSON，供已鉴权的本机渠道进程使用。"""
import runpy
from pathlib import Path

_bridge = runpy.run_path(str(Path(__file__).with_name("aetherisle_channel") / "bridge.py"))
forward = _bridge["forward"]
from_hermes = _bridge["from_hermes"]

if __name__ == "__main__":
    raise SystemExit(_bridge["main"]())
