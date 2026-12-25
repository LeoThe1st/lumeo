"""Runs `lumeo --check-update` against a local stand-in for GitHub.

    update_check.py lumeo.exe
"""
import http.server
import json
import os
import subprocess
import sys
import threading

REPO = "https://github.com/LeoThe1st/lumeo/"
agents = []


def release(version):
    name = f"lumeo-v{version}-windows-x64.zip"
    asset = {"name": name, "state": "uploaded", "browser_download_url": f"{REPO}releases/download/v{version}/{name}"}
    return json.dumps({"tag_name": f"v{version}", "html_url": f"{REPO}releases/tag/v{version}", "assets": [asset], "body": "я" * 40000})


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        agents.append(self.headers.get("User-Agent"))
        code, body = {"/new": (200, release("99.1.0")), "/old": (200, release("0.0.1"))}.get(self.path, (403, "{}"))
        self.send_response(302 if self.path == "/moved" else code)
        if self.path == "/moved":
            self.send_header("Location", "/new")
        self.end_headers()
        self.wfile.write(body.encode())

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()

link = f"99.1.0 is available: {REPO}releases/download/v99.1.0/lumeo-v99.1.0-windows-x64.zip"
failed = False
for path, code, want in (("new", 0, link), ("moved", 0, link), ("old", 0, "is the latest version"), ("limit", 1, "403")):
    env = {**os.environ, "LUMEO_UPDATE_URL": f"http://127.0.0.1:{server.server_port}/{path}"}
    p = subprocess.run([sys.argv[1], "--check-update"], env=env, capture_output=True, text=True, timeout=60)
    ok = p.returncode == code and want in p.stdout
    print("ok  " if ok else "FAIL", path, p.returncode, p.stdout.strip())
    failed |= not ok
print("agents:", set(agents))
sys.exit(failed or not all(a and a.startswith("lumeo/") for a in agents))
