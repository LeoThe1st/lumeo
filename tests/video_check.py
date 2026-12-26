"""Plays a clip in the packaged program and looks at the screen (Windows, CI).

    video_check.py lumeo.exe clip.mp4 chapters.mkv output-directory

The clip shows red | green over blue | white and is stored lying on its side.
The other one is red, then green, then blue, with subtitles in a file next to it.
"""
import ctypes
import ctypes.wintypes as wt
import json
import os
import subprocess
import sys
import time

from PIL import ImageGrab

exe, clip, chapters, out = (os.path.abspath(a) for a in sys.argv[1:5])
os.makedirs(out, exist_ok=True)
user32 = ctypes.windll.user32
user32.SetProcessDPIAware()


def window_of(pid):
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(hwnd, _):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(each, 0)
    return found[0] if found else None


def look(name, part=None):
    """Boxes around the red, green and blue parts of the screen, or of a part
    of it (the desktop has colours of its own)."""
    img = ImageGrab.grab().convert("RGB")
    img.save(os.path.join(out, name + ".png"))
    if part:
        img = img.crop(part)
    boxes = {}
    r, g, b = (c.point(lambda v: 255 if v > 200 else 0) for c in img.split())
    nr, ng, nb = (c.point(lambda v: 255 if v < 60 else 0) for c in img.split())
    from PIL import ImageChops

    both = lambda a, b, c: ImageChops.multiply(ImageChops.multiply(a, b), c)
    for color, mask in (("red", both(r, ng, nb)), ("green", both(nr, g, nb)), ("blue", both(nr, ng, b))):
        boxes[color] = mask.getbbox() if mask.histogram()[255] > 2000 else None
    print(f"  {name}: {boxes}")
    return boxes


def right(b):
    if not all(b.values()):
        return False
    mid = {k: ((v[0] + v[2]) / 2, (v[1] + v[3]) / 2) for k, v in b.items()}
    return mid["red"][0] < mid["green"][0] and mid["red"][1] < mid["blue"][1]


failed = []
for mode, gpu, env in (("gpu", True, {}), ("memory", False, {}), ("lost", True, {"LUMEO_TEST_VIDEO": "fail"})):
    print(f"--- {mode}")
    cfg = os.path.join(out, "cfg-" + mode)
    os.makedirs(cfg, exist_ok=True)
    with open(os.path.join(cfg, "config.json"), "w") as f:
        json.dump({"video_gpu": gpu, "autoplay_video": True, "loop_video": True, "check_updates": False}, f)
    env = {**os.environ, **env, "LUMEO_CONFIG_DIR": cfg, "LUMEO_MULTI_INSTANCE": "1", "RUST_LOG": "lumeo=info"}
    p = subprocess.Popen([exe, clip], env=env, stderr=subprocess.DEVNULL)
    ok = False
    for _ in range(20):
        time.sleep(1)
        ok = right(look(mode))
        if ok or p.poll() is not None:
            break
    time.sleep(2)
    hwnd = window_of(p.pid)
    if hwnd:
        for i in range(30):
            user32.SetWindowPos(hwnd, 0, 20, 20, 500 + i * 13, 450 + i * 7, 4)
            time.sleep(0.05)
        time.sleep(1.5)
        ok = right(look(mode + "-resized")) and ok
    alive = p.poll() is None
    p.kill()
    p.wait()
    with open(os.path.join(cfg, "lumeo.log"), encoding="utf-8", errors="replace") as f:
        log = f.read()
    print(log)
    on_gpu = "video is drawn on the graphics card" in log
    lost = "video goes on without the graphics card" in log
    expected = {"gpu": (True, False), "memory": (False, False), "lost": (True, True)}[mode]
    print(f"  picture {ok}, window {bool(hwnd)}, alive {alive}, on the graphics card {on_gpu}, gave up {lost}")
    if not (ok and hwnd and alive and (on_gpu, lost) == expected):
        failed.append(mode)

print("--- timeline")
cfg = os.path.join(out, "cfg-timeline")
os.makedirs(cfg, exist_ok=True)
with open(os.path.join(cfg, "config.json"), "w") as f:
    json.dump({"autoplay_video": False, "check_updates": False}, f)
env = {**os.environ, "LUMEO_CONFIG_DIR": cfg, "LUMEO_MULTI_INSTANCE": "1", "RUST_LOG": "lumeo=debug"}
p = subprocess.Popen([exe, chapters], env=env, stderr=subprocess.DEVNULL)
red = subtitles = preview = False
for _ in range(20):
    time.sleep(1)
    red = look("timeline")["red"]
    if red or p.poll() is not None:
        break
hwnd = window_of(p.pid)
if red and hwnd:
    user32.SetWindowPos(hwnd, 0, 20, 20, 900, 650, 4)
    time.sleep(1.5)
    red = look("timeline")["red"]
    # white letters over the red
    part = ImageGrab.grab().convert("RGB").crop(red)
    subtitles = sum(n for n, c in part.getcolors(1 << 24) if min(c) > 200) > 200
    size, corner = wt.RECT(), wt.POINT(0, 0)
    user32.GetClientRect(hwnd, ctypes.byref(size))
    user32.ClientToScreen(hwnd, ctypes.byref(corner))
    y = corner.y + size.bottom - 52
    for x in (0.5, 0.8, 0.9):
        user32.SetCursorPos(corner.x + int(size.right * x), y)
        time.sleep(0.3)
    for _ in range(10):
        time.sleep(0.5)
        b = look("timeline-hover", (corner.x, corner.y, corner.x + size.right, corner.y + size.bottom))
        # the frame over the timeline is blue, the video is still red
        preview = bool(b["blue"] and b["red"] and b["blue"][0] > size.right / 2)
        if preview:
            break
alive = p.poll() is None
p.kill()
p.wait()
with open(os.path.join(cfg, "lumeo.log"), encoding="utf-8", errors="replace") as f:
    print("".join(l for l in f if "timeline" in l or "WARN" in l or "ERROR" in l))
print(f"  subtitles {subtitles}, preview {preview}, alive {alive}")
if not (subtitles and preview and alive):
    failed.append("timeline")

if failed:
    sys.exit("failed: " + ", ".join(failed))
