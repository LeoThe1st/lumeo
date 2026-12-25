"""Updates a running copy of the program from a local stand-in for GitHub.

    update_install.py program-folder clip.mp4

The folder's files are packed as version 99.0.0 with small changes.
"""
import hashlib
import http.server
import io
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time
import zipfile

home, clip = (os.path.abspath(a) for a in sys.argv[1:3])
exe = os.path.join(home, "lumeo.exe" if os.name == "nt" else "lumeo")


def pack():
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        for f in os.listdir(home):
            # not the uninstaller
            if f.startswith("unins") or f.startswith("."):
                continue
            z.write(os.path.join(home, f), f)
        z.writestr("NEW.txt", "new")
        z.writestr("sub/added.txt", "added")
    return buf.getvalue()


archive = pack()
digest = hashlib.sha256(archive).hexdigest()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        base = f"http://127.0.0.1:{self.server.server_port}/"
        if self.path.endswith(".zip"):
            body = archive
        else:
            asset = {
                "name": "lumeo-v99.0.0-windows-x64.zip",
                "state": "uploaded",
                "size": len(archive),
                "digest": "sha256:" + (digest if self.path == "/good" else "0" * 64),
                "browser_download_url": base + "a.zip",
            }
            body = json.dumps({"tag_name": "v99.0.0", "html_url": base + "page", "assets": [asset]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()


def run(kind):
    cfg = tempfile.mkdtemp(prefix="lumeo-update-")
    with open(os.path.join(cfg, "config.json"), "w") as f:
        json.dump({"autoplay_video": True}, f)
    env = {
        **os.environ,
        "LUMEO_UPDATE_URL": f"http://127.0.0.1:{server.server_port}/{kind}",
        "LUMEO_TEST_UPDATE": "1",
        "LUMEO_CONFIG_DIR": cfg,
        "LUMEO_MULTI_INSTANCE": "1",
        "RUST_LOG": "lumeo=info",
        "NO_PROXY": "127.0.0.1",
    }
    p = subprocess.Popen([exe, clip], env=env, stderr=subprocess.DEVNULL)
    log = ""
    for _ in range(60):
        time.sleep(1)
        p.poll()  # or it stays as a zombie
        with open(os.path.join(cfg, "lumeo.log"), encoding="utf-8", errors="replace") as f:
            log = f.read()
        if kind == "bad" and "checksum" in log or log.count("first frame") == 2 or "ERROR" in log:
            break
    time.sleep(4)
    with open(os.path.join(cfg, "lumeo.log"), encoding="utf-8", errors="replace") as f:
        log = f.read()
    if kind == "good" and sys.platform == "linux" and p.poll() is not None:
        running = subprocess.run(["pgrep", "-f", exe], capture_output=True, text=True).stdout.split()
        print("runs from", [os.readlink(f"/proc/{n}/exe") for n in running])
    pids = [int(n) for n in re.findall(r"\(pid (\d+)\)", log)]
    first_ended = p.poll() is not None
    print(f"--- {kind}\n{log}")
    for pid in pids:
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass
    time.sleep(1)
    return log, pids, first_ended


def read(name):
    try:
        with open(os.path.join(home, name)) as f:
            return f.read()
    except OSError:
        return None


log, pids, ended = run("bad")
bad = "wrong checksum" in log and len(pids) == 1 and not ended and read("NEW.txt") is None
bad = bad and not os.path.exists(os.path.join(home, ".lumeo-update"))
print("a damaged archive is refused:", bad)

log, pids, ended = run("good")
good = "updated to 99.0.0" in log and len(pids) == 2 and ended
good = good and read("NEW.txt") == "new" and read(os.path.join("sub", "added.txt")) == "added"
clean = not os.path.exists(os.path.join(home, ".lumeo-update"))
# the clip is open again: libmpv was loaded in the new program too
again = log.count("loaded libmpv") == 2
print(f"updated: {good}, cleaned up: {clean}, same tab: {again}")
sys.exit(not (bad and good and clean and again))
