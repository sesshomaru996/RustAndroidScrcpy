"""Non-mutating MCP smoke test against one authorized, awake Android device."""
import argparse
import json
import os
import statistics
import subprocess
import time
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("device", help="ADB serial or Wi-Fi IP")
parser.add_argument("--exe", default="dist/RustAndroidScrcpy/ras.exe")
parser.add_argument("--benchmark", action="store_true", help="Compare UI backends on a static screen instead of running smoke tests")
args = parser.parse_args()
env = {**os.environ, "RAS_PROFILE": "automation"}
env.pop("RAS_SESSION", None)
exe = str(Path(args.exe).resolve())
with subprocess.Popen([exe, "mcp", "--stdio"], env=env, stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE, text=True, encoding="utf-8") as server:
    def rpc(method, params):
        msg = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        server.stdin.write(json.dumps(msg) + "\n")
        server.stdin.flush()
        reply = json.loads(server.stdout.readline())
        assert reply["id"] == 1 and "result" in reply, reply.get("error")
        return reply["result"]

    def call(tool, **arguments):
        result = rpc("tools/call", {"name": tool, "arguments": arguments})
        assert not result["isError"], (tool, result["content"][0]["text"][:200])
        return json.loads(result["content"][0]["text"])

    try:
        info = rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                  "clientInfo": {"name": "smoke", "version": "1"}})
        assert info["serverInfo"]["name"] == "RustAndroidScrcpy"
        server.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        assert len(rpc("tools/list", {})["tools"]) == 12
        serial = call("device", action="select", device=args.device)["selected"]
        if args.benchmark:
            def measure(backend, count):
                times = []
                for _ in range(count):
                    start = time.perf_counter()
                    snap = call("snapshot", backend=backend, limit=1000)
                    times.append((time.perf_counter() - start) * 1000)
                    assert snap["backend"] == backend and snap["total"] > 0
                    assert "next_offset" not in snap, "Screen too large for this benchmark"
                    comparable = (snap["package"], snap["total"], snap["ui"])
                    if not screens:
                        screens.append(comparable)
                    assert comparable == screens[0], "UI changed or backends disagree; compare on a static screen"
                return times

            screens = []
            try:
                basic = statistics.median(measure("basic", 3))
                cold, *warm = measure("persistent", 11)
                median = statistics.median(warm)
                print(f"Same {screens[0][1]} elements. Basic median (3): {basic:.1f} ms; "
                      f"cold: {cold:.1f} ms; warm median (10): {median:.1f} ms; {basic/median:.1f}x")
            finally:
                call("session", action="inspector_stop")
            raise SystemExit(0)
        package = call("app", action="current")["package"]
        snap = call("snapshot")
        assert snap["total"] > 0
        size = len(json.dumps(snap, ensure_ascii=False, separators=(",", ":")).encode())
        print(f"Snapshot: {snap['raw_bytes']} -> {size} bytes")
        result = call("run", steps=[{"tool": "app", "action": "info", "package": package},
                                    {"tool": "snapshot", "mode": "delta", "limit": 5}])
        assert result["passed"] == 2 and Path(result["report"]).is_file()
        other = subprocess.run([exe, "run", "--device", serial, "-"], input='{"steps":[{"tool":"snapshot"}]}',
                               env=env, capture_output=True, text=True, timeout=30)
        assert other.returncode and "leased" in other.stderr
        logs = call("debug", package=package, since=15, limit=2)
        assert Path(logs["artifact"]).is_file()
        print(f"Debug: {logs['raw_bytes']} bytes sampled; {logs['crashes']} crash/ANR markers")
        image = rpc("tools/call", {"name":"screenshot","arguments":{"mode":"thumbnail","inline":True}})
        assert image["content"][1]["data"].startswith("iVBOR")
        limited = call("snapshot", mode="full", max_bytes=512)
        assert limited["truncated"] and call("session", action="read", name=limited["artifact"])["text"]
        print("PASS: stdio, discovery, workflow, lease, debug, PNG, response budget and artifact")
    finally:
        if "serial" in locals():
            rpc("tools/call", {"name":"session","arguments":{"action":"release"}})
        server.stdin.close()
