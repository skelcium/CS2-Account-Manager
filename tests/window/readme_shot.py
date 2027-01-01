"""Takes the README picture, title bar included, with made-up accounts. Usage: python tests/window/readme_shot.py docs
Build first: cargo build --workspace --examples. Needs: pip install websockets pillow"""
import asyncio, ctypes, os, subprocess, tempfile
from ctypes import c_void_p as P, wintypes
from PIL import Image, ImageDraw
from run import App, BIN, OUT

u, g, dwm = ctypes.windll.user32, ctypes.windll.gdi32, ctypes.windll.dwmapi
u.SetProcessDpiAwarenessContext(P(-4))  # real pixels
for f in (u.GetWindowDC, g.CreateCompatibleDC, g.CreateCompatibleBitmap, g.SelectObject): f.restype = P

def window_of(pid):
    found = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, P, P)
    def look(h, _):
        owner = wintypes.DWORD(); u.GetWindowThreadProcessId(P(h), ctypes.byref(owner)); text = ctypes.create_unicode_buffer(99); u.GetWindowTextW(P(h), text, 99)
        if owner.value == pid and text.value == "CS2 Account Manager": found.append(h)
        return True
    u.EnumWindows(look, None)
    return P(found[0])

def rect(h, visible=False):
    r = wintypes.RECT()
    if visible: dwm.DwmGetWindowAttribute(h, 9, ctypes.byref(r), 16)  # without the invisible resize border
    else: u.GetWindowRect(h, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom

def capture(h):
    left, top, right, bottom = rect(h); w, t = right - left, bottom - top
    dc = P(u.GetWindowDC(h)); mem = P(g.CreateCompatibleDC(dc)); bmp = P(g.CreateCompatibleBitmap(dc, w, t)); g.SelectObject(mem, bmp)
    assert u.PrintWindow(h, mem, 2)
    head = (ctypes.c_int32 * 10)(40, w, -t, 1 | 32 << 16); data = ctypes.create_string_buffer(w * t * 4); g.GetDIBits(mem, bmp, 0, t, data, head, 0)
    v = rect(h, True)
    return Image.frombuffer("RGB", (w, t), data.raw, "raw", "BGRX", 0, 1).crop((v[0] - left, v[1] - top, v[2] - left, v[3] - top))

async def main():
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        subprocess.run([BIN / "examples" / "seed_demo.exe"], env=dict(os.environ, CS2_ACCOUNTS_DIR=d), check=True)
        async with App(d) as a:
            h = window_of(a.proc.pid)
            # Only as tall as the list, without the empty space below.
            spare = await a.js("(innerHeight - [...document.querySelectorAll('#list li')].at(-1).getBoundingClientRect().bottom - 12) * devicePixelRatio")
            left, top, right, bottom = rect(h); u.SetWindowPos(h, None, 0, 0, right - left, bottom - top - int(spare), 0x16)  # keep place, order and focus
            await asyncio.sleep(1)
            assert not a.errors, a.errors
            image = capture(h)
    corners = Image.new("L", (image.width * 4, image.height * 4)); ImageDraw.Draw(corners).rounded_rectangle((0, 0, corners.width - 1, corners.height - 1), 48, 255)
    image.putalpha(corners.resize(image.size, Image.LANCZOS)); image.save(OUT / "screenshot.png"); print(image.size)

asyncio.run(main())
