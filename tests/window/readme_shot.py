"""Takes the README picture with made-up accounts. Usage: python tests/window/readme_shot.py docs
Build first: cargo build --workspace --examples"""
import asyncio, base64, os, subprocess, tempfile
from run import App, BIN, OUT

async def main():
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        subprocess.run([BIN / "examples" / "seed_demo.exe"], env=dict(os.environ, CS2_ACCOUNTS_DIR=d), check=True)
        async with App(d) as a:
            await asyncio.sleep(1)
            # Only as tall as the list, without the empty space below.
            size = await a.js("({x: 0, y: 0, width: innerWidth, height: Math.min(innerHeight, [...document.querySelectorAll('#list li')].at(-1).getBoundingClientRect().bottom + 12), scale: 1})")
            r = await a.cmd("Page.captureScreenshot", format="png", clip=size)
            (OUT / "screenshot.png").write_bytes(base64.b64decode(r["data"]))
            assert not a.errors, a.errors

asyncio.run(main())
