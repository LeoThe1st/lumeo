"""Uses the packaged program with injected fingers (Windows, CI).

    touch_check.py lumeo.exe output-directory
"""
import ctypes
import ctypes.wintypes as wt
import json
import os
import subprocess
import sys
import time

from PIL import Image, ImageGrab

exe, out = (os.path.abspath(a) for a in sys.argv[1:3])
os.makedirs(out, exist_ok=True)
user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.SetProcessDPIAware()


class POINTER_INFO(ctypes.Structure):
    _fields_ = [
        ("pointerType", wt.DWORD),
        ("pointerId", wt.UINT),
        ("frameId", wt.UINT),
        ("pointerFlags", wt.UINT),
        ("sourceDevice", wt.HANDLE),
        ("hwndTarget", wt.HWND),
        ("ptPixelLocation", wt.POINT),
        ("ptHimetricLocation", wt.POINT),
        ("ptPixelLocationRaw", wt.POINT),
        ("ptHimetricLocationRaw", wt.POINT),
        ("dwTime", wt.DWORD),
        ("historyCount", wt.UINT),
        ("InputData", ctypes.c_int32),
        ("dwKeyStates", wt.DWORD),
        ("PerformanceCount", ctypes.c_uint64),
        ("ButtonChangeType", ctypes.c_int),
    ]


class POINTER_TOUCH_INFO(ctypes.Structure):
    _fields_ = [
        ("pointerInfo", POINTER_INFO),
        ("touchFlags", wt.UINT),
        ("touchMask", wt.UINT),
        ("rcContact", wt.RECT),
        ("rcContactRaw", wt.RECT),
        ("orientation", wt.UINT),
        ("pressure", wt.UINT),
    ]


IN_RANGE, IN_CONTACT, DOWN, UPDATE, UP = 0x2, 0x4, 0x10000, 0x20000, 0x40000


def inject(flags, points):
    a = (POINTER_TOUCH_INFO * len(points))()
    for i, (x, y) in enumerate(points):
        p = a[i].pointerInfo
        p.pointerType = 2
        p.pointerId = i
        p.pointerFlags = flags
        p.ptPixelLocation = wt.POINT(int(x), int(y))
        a[i].touchMask = 1
        a[i].rcContact = wt.RECT(int(x) - 2, int(y) - 2, int(x) + 2, int(y) + 2)
    if not user32.InjectTouchInput(len(points), a):
        raise ctypes.WinError(ctypes.get_last_error())


def drag(paths, steps=12):
    """Move one or more fingers from the first to the second point of each pair."""
    at = lambda k: [(x0 + (x1 - x0) * k / steps, y0 + (y1 - y0) * k / steps) for (x0, y0), (x1, y1) in paths]
    inject(DOWN | IN_RANGE | IN_CONTACT, at(0))
    for k in range(1, steps + 1):
        time.sleep(0.016)
        inject(UPDATE | IN_RANGE | IN_CONTACT, at(k))
    inject(UP, at(steps))
    time.sleep(1.2)


def look(name):
    """Main colour of the photo and its box."""
    img = ImageGrab.grab().convert("RGB")
    img.save(os.path.join(out, name + ".png"))
    best = None
    chans = img.split()
    for i, color in enumerate(("red", "green", "blue")):
        mask = None
        for k, c in enumerate(chans):
            m = c.point((lambda v: 255 if v > 200 else 0) if k == i else (lambda v: 255 if v < 60 else 0)).convert("1")
            from PIL import ImageChops

            mask = m if mask is None else ImageChops.logical_and(mask, m)
        n = mask.convert("L").histogram()[255]
        if best is None or n > best[1]:
            best = (color, n, mask.getbbox())
    print(f"  {name}: {best}")
    return best


photos = os.path.join(out, "photos")
os.makedirs(photos, exist_ok=True)
for name, color in (("1", (255, 0, 0)), ("2", (0, 255, 0)), ("3", (0, 0, 255))):
    Image.new("RGB", (300, 200), color).save(os.path.join(photos, name + ".png"))
cfg = os.path.join(out, "cfg")
os.makedirs(cfg, exist_ok=True)
with open(os.path.join(cfg, "config.json"), "w") as f:
    json.dump({"check_updates": False}, f)
if not user32.InitializeTouchInjection(2, 1):
    raise ctypes.WinError(ctypes.get_last_error())
env = {**os.environ, "LUMEO_CONFIG_DIR": cfg, "LUMEO_MULTI_INSTANCE": "1", "RUST_LOG": "lumeo=info"}
p = subprocess.Popen([exe, os.path.join(photos, "1.png")], env=env, stderr=subprocess.DEVNULL)
failed = []


def check(what, ok):
    print("ok  " if ok else "FAIL", what)
    if not ok:
        failed.append(what)


try:
    for _ in range(20):
        time.sleep(1)
        first = look("start")
        if first[0] == "red" and first[1] > 20000:
            break
    x0, y0, x1, y1 = first[2]
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    drag([((cx + 100, cy), (cx - 100, cy + 5))])
    check("swipe left: next photo", look("next")[0] == "green")
    drag([((cx - 100, cy), (cx + 100, cy + 5))])
    back = look("back")
    check("swipe right: previous photo", back[0] == "red")
    drag([((cx - 40, cy), (cx - 100, cy)), ((cx + 40, cy), (cx + 100, cy))])
    big = look("pinch")
    check("two fingers: larger", big[0] == "red" and big[1] > back[1] * 2)
    check("still running", p.poll() is None)
finally:
    p.kill()
    p.wait()
sys.exit("failed: " + ", ".join(failed) if failed else 0)
