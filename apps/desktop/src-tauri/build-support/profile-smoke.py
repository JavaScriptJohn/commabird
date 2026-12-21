#!/usr/bin/env python3
"""Check the native app's read-only MCP mode using temporary, synthetic profiles."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def profile_dirs(home):
    if sys.platform == "darwin":
        return (home / "Library" / "Application Support",) * 2
    if os.name == "nt":
        return (home / "Roaming",) * 2
    return home / ".config", home / ".local" / "share"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="commabird-profiles-") as folder:
        home = Path(folder)
        config, data = profile_dirs(home)
        env = dict(os.environ, HOME=folder, USERPROFILE=folder, APPDATA=str(config),
                   XDG_CONFIG_HOME=str(config), XDG_DATA_HOME=str(data), LOCALAPPDATA=str(data),
                   TMPDIR=folder, TMP=folder, TEMP=folder)

        def write(app_id, text, allowed):
            settings = config / app_id / "settings.json"
            history = data / app_id / "history.json"
            for p in (settings, history):
                p.parent.mkdir(parents=True, exist_ok=True)
            prefs = {} if allowed is None else {"mcpDictations": allowed}
            settings.write_text(json.dumps({"prefs": prefs}), encoding="utf-8")
            entry = dict(id="1234", text=text, raw=text, createdAt=1775520000000,
                         durationMs=2400, words=3)
            history.write_text(json.dumps([entry]), encoding="utf-8")

        def request(n, method, **params):
            return json.dumps(dict(jsonrpc="2.0", id=n, method=method, params=params)) + "\n"

        calls = request(1, "initialize", protocolVersion="2025-11-25")
        calls += request(2, "tools/call", name="list_recent", arguments={"kind": "dictations"})
        calls += request(3, "tools/call", name="search", arguments={"query": "marker"})
        write("app.commabird.desktop", "other profile marker", True)
        for allowed in (None, True, False):
            write("app.commabird.source", "source profile marker", allowed)
            before = {p: p.read_bytes() for p in home.rglob("*.json")}
            run = subprocess.run([binary, "--mcp"], input=calls, text=True, capture_output=True,
                                 env=env, check=True, timeout=30)
            init, *tools = [json.loads(line)["result"] for line in run.stdout.splitlines()]
            if init["serverInfo"]["name"] != "commabird-source" or len(tools) != 2:
                raise RuntimeError("Unexpected server identity or response count")
            if "other profile marker" in run.stdout:
                raise RuntimeError("An entry from the other profile was returned")
            for tool in tools:
                text = tool["content"][0]["text"]
                if ("source profile marker" in text) != bool(allowed):
                    raise RuntimeError("Sharing did not follow the source profile preference")
            if before != {p: p.read_bytes() for p in home.rglob("*.json")}:
                raise RuntimeError("Read-only access changed a profile")
    print("Passed: independent profiles, sharing off by default, opt-in, revocation and read-only access.")


if __name__ == "__main__":
    main()
