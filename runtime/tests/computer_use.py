"""Interactive macOS acceptance test. Requires a human at the keyboard.

Uses two fresh Codex threads and the installed Computer Use plugin with a
loopback model. Never submit an answer here. Keep the real window result in
the disposable test environment and print only outcome classifications.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from fixture import encode, fixture, marks
from mcp_cli import setup


def configure(home, srv, plugin):
    options = setup(home, srv)
    # The installed native Computer Use service needs the real macOS user.
    # Codex threads, the model endpoint and Legato data remain isolated.
    options["env"]["HOME"] = str(Path.home())
    options["env"]["TMPDIR"] = tempfile.gettempdir()
    spec = json.loads(plugin.read_text())["mcpServers"]["cua_repl"]
    config = home / ".codex/config.toml"
    lines = [config.read_text().split("[mcp_servers.demo]")[0], "[mcp_servers.cua_repl]", "tool_timeout_sec=600"]
    for k in ("command", "args", "enabled_tools", "omit_tools_from", "startup_timeout_sec"):
        if k in spec:
            lines.append(k + "=" + encode(spec[k]))
    lines.append("[mcp_servers.cua_repl.env]")
    lines.extend(encode(k) + "=" + encode(v) for k, v in spec["env"].items())
    config.write_text("\n".join(lines) + "\n")
    return options


def test(app, home, srv, plugin, bundle, name, choice):
    opts = configure(home, srv, plugin)
    binary = str(app / "Contents/MacOS/legato-runtime")
    marks[3] = "本次验证已结束。请查看上方的授权决定和工具状态。"
    srv.tool = ("js", {"code": "let app = await cua.getApp(" + encode(bundle) + ");",
                       "title": "仅验证应用窗口访问"}, "mcp__cua_repl")

    def cli(*args):
        result = subprocess.run([binary, *args], timeout=15, check=True, **opts)
        return json.loads(result.stdout)

    window = None
    try:
        for i, (label, phase) in enumerate([("拒绝", "declined"), ("允许本次请求", "allowed")], 1):
            if choice != "both" and choice != phase:
                continue
            srv.tool_result = None
            title = f"验证 {i} · {name} · {label}"
            sid = str(cli("new", title)["session"])
            cli("send", sid, "codex", f"仅检查{name}窗口是否可访问，不操作任何控件。请在授权卡选择「{label}」。")
            worker = subprocess.Popen([binary, "once"], **opts)
            try:
                deadline = time.monotonic() + 45
                while not cli("inbox") and worker.poll() is None and time.monotonic() < deadline:
                    time.sleep(.15)
                if not cli("inbox"):
                    raise SystemExit("未触发新授权，未通过实机验收")
                if window is None:
                    window = subprocess.Popen([str(app / "Contents/MacOS/Legato")],
                        env=opts["env"], cwd=home, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                print(f"请打开验证版「{title}」或收件箱，亲自点选「{label}」。", flush=True)
                out, _ = worker.communicate(timeout=615)
            finally:
                if worker.poll() is None:
                    worker.terminate()
                    worker.wait(timeout=10)
            doc = json.loads(out)
            phases = [e["data"]["phase"] for e in doc["activity"] if e["kind"] == "interaction"]
            result = srv.tool_result[0]["output"] if srv.tool_result else ""
            denied = "not approved" in result or "user rejected" in result
            found = "Window:" in result and (name.replace(" ", "") in result.replace(" ", "") or bundle in result)
            print("轮次", i, doc["turns"][-1]["state"], "授权与执行状态", phases,
                  "获取目标窗口", found, "访问被拒", denied, flush=True)
            if (phase not in phases or doc["turns"][-1]["state"] != "done"
                    or (i == 1 and (found or not denied)) or (i == 2 and (not found or denied))):
                raise SystemExit("应用访问未通过，未重试")
        time.sleep(5)
    finally:
        if window and window.poll() is None:
            window.terminate()
            window.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="isolated development Legato.app")
    parser.add_argument("--choice", choices=["both", "declined", "allowed"], default="both")
    parser.add_argument("--bundle", default="com.tencent.QQMusicMac")
    parser.add_argument("--name", default="QQ音乐")
    args = parser.parse_args()
    if sys.platform != "darwin" or not args.app.is_dir():
        parser.error("需要 macOS 开发版应用路径")
    plugins = Path.home() / ".codex/plugins/cache/openai-bundled/unified-computer-use"
    manifests = list(plugins.glob("*/.mcp.json"))
    if not manifests:
        parser.error("本机未发现 Computer Use 插件")
    model = fixture()
    try:
        with tempfile.TemporaryDirectory(prefix="legato-cua-") as d:
            test(args.app.resolve(), Path(d).resolve(), model, max(manifests, key=lambda p: p.stat().st_mtime),
                 args.bundle, args.name, args.choice)
    finally:
        model.shutdown()
        model.server_close()
