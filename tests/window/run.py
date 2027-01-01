"""Drives the real app window with fake accounts. Usage: python tests/window/run.py OUTDIR [--no-login]
--no-login leaves out the live wrong login: Steam blocks logins for a while after too many of those.
Uses a throwaway folder, so saved accounts are untouched. Build first: cargo build --workspace --examples. Needs: pip install websockets"""
import asyncio, base64, ctypes, json, os, pathlib, random, shutil, socket, subprocess, sys, tempfile, time, urllib.request, winreg, zlib
import websockets
ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = pathlib.Path(sys.argv[1]); OUT.mkdir(parents=True, exist_ok=True)
BIN = ROOT / "target" / "debug"
APP = os.environ.get("CS2_TEST_APP", BIN / "cs2-accounts-app.exe")  # set it to test a release file
STEAM = r"Software\cs2-accounts-test\Steam"  # never the real one
fails = 0

def ok(label, good, extra=""):
    global fails
    fails += not good
    print("ok  " if good else "FAIL", label, "" if good else extra)

class App:
    def __init__(self, folder): self.folder = folder
    async def __aenter__(self):
        with socket.socket() as s: s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]
        env = dict(os.environ, CS2_ACCOUNTS_DIR=self.folder, CS2_ACCOUNTS_STEAM_KEY=STEAM, CS2_ACCOUNTS_STEAM_WAIT="3", WEBVIEW2_USER_DATA_FOLDER=self.folder + "\\web",
                   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={port}")
        self.proc = subprocess.Popen([APP], env=env)
        for _ in range(100):
            try:
                t = [x for x in json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json")) if x["type"] == "page"]
                if t: break
            except OSError: pass
            time.sleep(.1)
        self.ws = await websockets.connect(t[0]["webSocketDebuggerUrl"], max_size=None); self.n = 0; self.errors = []
        await self.cmd("Runtime.enable"); await self.cmd("Log.enable"); await self.cmd("Emulation.setFocusEmulationEnabled", enabled=True); await asyncio.sleep(1); return self
    async def __aexit__(self, *a): self.proc.terminate(); self.proc.wait(10)
    async def cmd(self, m, **p):
        self.n += 1; i = self.n; await self.ws.send(json.dumps({"id": i, "method": m, "params": p}))
        while True:
            r = json.loads(await self.ws.recv())
            if r.get("method") == "Runtime.exceptionThrown": self.errors.append(r["params"]["exceptionDetails"].get("exception", {}).get("description", "?"))
            if r.get("method") == "Log.entryAdded" and r["params"]["entry"]["level"] == "error": self.errors.append(r["params"]["entry"]["text"])
            if r.get("id") == i: return r.get("result", r)
    async def js(self, e):
        r = await self.cmd("Runtime.evaluate", expression=e, returnByValue=True, awaitPromise=True)
        if "exceptionDetails" in r: raise RuntimeError(r["exceptionDetails"]["exception"].get("description"))
        return r["result"].get("value")
    async def until(self, e, seconds=20):
        for _ in range(seconds * 10):
            if await self.js(e): return True
            await asyncio.sleep(.1)
        return False
    async def shot(self, name):
        r = await self.cmd("Page.captureScreenshot", format="png"); (OUT / name).write_bytes(base64.b64decode(r["data"]))

STATUS = "[...document.querySelectorAll('.state')].map(e=>e.textContent)"
NAMES = "[...document.querySelectorAll('.alias')].map(e=>e.textContent)"

def steam(**values):
    """Changes the stand-in's registry values."""
    for name, v in values.items():
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, STEAM + ("\\ActiveProcess" if name == "ActiveUser" else "")) as k:
            winreg.SetValueEx(k, name, 0, winreg.REG_SZ if isinstance(v, str) else winreg.REG_DWORD, v)

async def play_test():
    """The Play button, with a stand-in for Steam."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        subprocess.run([BIN / "examples" / "seed_fake.exe"], env=dict(os.environ, CS2_ACCOUNTS_DIR=d), check=True)
        home = pathlib.Path(d) / "Steam"; (home / "config").mkdir(parents=True); shutil.copy(BIN / "examples" / "fake_steam.exe", home / "steam.exe")
        users, log = home / "config" / "loginusers.vdf", home / "log.txt"
        block = lambda i, name, remember, auto: f'\t"{i}"\n\t{{\n\t\t"AccountName"\t\t"{name}"\n\t\t"RememberPassword"\t\t"{remember}"\n\t\t"AutoLogin"\t\t"{auto}"\n\t}}\n'
        ids = {n: 76561197960265729 + i for n, i in (("fake_clear", 3), ("fake_over", 2), ("main_account", 0))}
        users.write_text('"users"\n{\n' + block(ids["fake_clear"], "fake_clear", 1, 0) + block(ids["fake_over"], "fake_over", 0, 1) + "}\n", newline="\n"); before = users.read_text()
        logins = home / "local.vdf"; key = lambda n: f'"{zlib.crc32(n.encode()):x}1"'
        cache = lambda *l: '"MachineUserConfigStore"\n{\n\t"ConnectCache"\n\t{\n' + "".join(l) + "\t}\n}\n"
        logins.write_text(cache(f'\t\t{key("fake_clear")}\t\t"steams-own"\n'), newline="\n"); own = logins.read_text()
        steam(SteamExe=str(home / "steam.exe").replace("\\", "/"), AutoLoginUser="fake_over", RunningAppID=0, ActiveUser=0)
        auto = lambda: winreg.QueryValueEx(winreg.OpenKey(winreg.HKEY_CURRENT_USER, STEAM), "AutoLoginUser")[0]
        lines = lambda: log.read_text().splitlines() if log.exists() else []
        try:
            async with App(d) as a:
                async def play(name, seconds=10):
                    await a.until(f"[...document.querySelectorAll('li')].some(l=>l.innerText.includes('{name}'))", 5)  # the list loads after the page
                    await a.js(f"[...document.querySelectorAll('li')].find(l=>l.innerText.includes('{name}')).querySelector('.play').click()")
                    await a.until("opening===null", seconds); await asyncio.sleep(.3)
                    return await a.js("$('notice').textContent+$('problem').textContent")
                said = await play("fake_clear")
                ok("Play logs Steam in", said == "Steam is logged in as fake_clear." and auto() == "fake_clear" and lines() == ["start "], (said, auto(), lines()))
                ok("only the login choice changed", users.read_text() == '"users"\n{\n' + block(ids["fake_clear"], "fake_clear", 1, 1) + block(ids["fake_over"], "fake_over", 0, 0) + "}\n")
                ok("Steam's own saved login is kept", logins.read_text() == own)
                ok("old list backed up", (pathlib.Path(d) / "loginusers.vdf.backup").read_text() == before); await a.shot("play.png")
                steam(RunningAppID=730); said = await play("fake_over")
                ok("never closes a running game", "close your game first" in said and len(lines()) == 1 and auto() == "fake_clear", (said, lines()))
                steam(RunningAppID=0); said = await play("fake_over")
                ok("switches by closing Steam first", said == "Steam is logged in as fake_over." and lines() == ["start ", "start -shutdown", "start "], (said, lines()))
                now = logins.read_text()
                ok("hands over our login, keeps the other", key("fake_over") in now and "steams-own" in now and "not.a.token" not in now, now)
                said = await play("fake_over")
                ok("already logged in", "already logged in" in said and lines()[3:] == ["start "], (said, lines()))
                said = await play("main_account")
                ok("account Steam doesn't know", said == "Steam is logged in as main_account." and auto() == "main_account" and key("main_account") in logins.read_text(), said)
                (home / "refuse").write_text(""); said = await play("fake_clear")
                ok("says so when Steam wants a password", "log in there once" in said, said)
                ok("no page errors (play)", not a.errors, a.errors)
        finally:
            for _ in range(2): (home / "stop").write_text(""); time.sleep(.6)
            for k in (STEAM + "\\ActiveProcess", STEAM, r"Software\cs2-accounts-test"): winreg.DeleteKey(winreg.HKEY_CURRENT_USER, k)

async def single_test():
    """Opening the app twice brings back the window that is already open."""
    u = ctypes.windll.user32; u.IsIconic.argtypes = [ctypes.c_void_p]; u.ShowWindow.argtypes = [ctypes.c_void_p, ctypes.c_int]
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d, tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as other:
        async with App(d) as a:
            found = []
            @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
            def look(h, _):
                pid = ctypes.c_ulong(); u.GetWindowThreadProcessId(ctypes.c_void_p(h), ctypes.byref(pid)); text = ctypes.create_unicode_buffer(99); u.GetWindowTextW(ctypes.c_void_p(h), text, 99)
                if pid.value == a.proc.pid and text.value == "CS2 Account Manager": found.append(h)
                return True
            u.EnumWindows(look, None); u.ShowWindow(found[0], 7); time.sleep(.5); small = u.IsIconic(found[0])  # 7: minimise without taking focus
            second = subprocess.Popen([APP], env=dict(os.environ, CS2_ACCOUNTS_DIR=d)); code = second.wait(10); time.sleep(.5)
            ok("second copy closes itself", code == 0 and a.proc.poll() is None, code)
            ok("and brings back the first", small and not u.IsIconic(found[0]), (small, len(found)))
            async with App(other) as b: ok("other data folders are separate", b.proc.poll() is None)

async def main():
    await single_test()
    await play_test()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        async with App(d) as a:
            ok("empty state", await a.js("!document.getElementById('empty').hidden && document.getElementById('check-all').disabled"))
            await a.shot("empty.png")
            await a.js("document.getElementById('add').click()"); await a.shot("login.png")
            user = f"zz{random.getrandbits(60):x}"
            if "--no-login" not in sys.argv:
                await a.js(f"user.value='{user}'; password.value='not-a-password'; credentials.requestSubmit()")
                ok("shows progress", await a.js("document.querySelector('#credentials .primary').textContent") == "Logging in…")
                ok("live wrong login explained", await a.until("document.querySelector('#credentials .error').textContent.match(/wrong username or password|refusing logins from here/)?.length===1"), await a.js("document.querySelector('#credentials .error').textContent"))
                ok("password field emptied", await a.js("password.value") == "")
                await a.shot("login-error.png")
            await a.js("window.__TAURI__.event.emit('guard',{code:true,approve:true})")
            ok("asks for guard code", await a.until("!guard.hidden && document.activeElement.id==='code'", 3)); await a.shot("guard.png")
            await a.js("window.__TAURI__.event.emit('guard',{code:false,approve:true})")
            ok("approve-only hides code", await a.until("document.getElementById('code-field').hidden", 3))
            await a.js("document.querySelector('#guard .cancel').click(); document.getElementById('add').click()")
            ok("reopens clean", await a.js("!credentials.hidden && guard.hidden && user.value===''"))
            errs = a.errors
        ok("no page errors (empty)", not errs, errs)
        subprocess.run([BIN / "examples" / "seed_fake.exe"], env=dict(os.environ, CS2_ACCOUNTS_DIR=d), check=True)
        async with App(d) as a:
            s = await a.js(STATUS); names = await a.js(NAMES); print("    ", s)
            ok("playable first, then shortest cooldown, banned last", names[-3:] == ["Northwind", "<b>Kettle</b> enjoyer", "fake_vac"], names)
            ok("every state shown", set(s[:6]) == {"Likely over", "Ready", "Check again", "In CS2 now", "Unclear", "Not checked"} and s[-2].startswith("6d ") and s[-1] == "VAC banned", s)
            ok("banned row dimmed", await a.js("getComputedStyle(document.querySelector('li:last-child .title')).opacity<.6"))
            ok("community bans marked and dimmed", await a.js("[...document.querySelectorAll('li')].filter(l=>l.querySelector('.community')).map(l=>l.querySelector('.alias').textContent+l.classList.contains('banned')).sort().join()") == "<b>Kettle</b> enjoyertrue" and await a.js("(b=>getComputedStyle(b).opacity==='1'&&getComputedStyle(b.closest('li').querySelector('.title')).opacity<.6)(document.querySelector('.community'))"))
            await a.js("document.querySelector('.community').focus()"); ok("community ban card", "not a VAC ban" in await a.js("pop.innerText")); await a.js("document.activeElement.blur()")
            await a.js("window.real=rows; rows=rows.map(r=>r.name==='fake_clear'?{...r,community_banned:true}:r); render()")
            got = await a.js("(l=>[[...document.querySelectorAll('#list li')].indexOf(l)-rows.length, l.querySelector('.state').textContent, !!l.querySelector('.play.ready'), document.querySelector('#filters b').textContent, rows.filter(isReady).length])([...document.querySelectorAll('#list li')].find(l=>l.innerText.includes('fake_clear')))")
            ok("community ban goes above VAC bans and isn't ready", got == [-2, "No cooldown", False, "1", 1], got); await a.shot("community.png"); await a.js("rows=real; render()")
            count = "document.querySelector('#filters b').textContent"; ok("ready count", await a.js(count) == "2", await a.js(count))
            await a.js("checking.add(rows.find(r=>r.name==='fake_clear').id); render()"); ok("count holds while checking", await a.js(count) == "2"); await a.js("checking.clear(); render()")
            await asyncio.sleep(1.5); ok("countdown moves", (await a.js(STATUS))[-3] != s[-3])
            ok("no sideways scroll", await a.js("document.querySelector('main').scrollWidth<=document.querySelector('main').clientWidth"))
            ok("all pictures load", await a.until("[...document.images].every(i=>i.complete&&i.naturalWidth)", 8), await a.js("[...document.images].filter(i=>!i.naturalWidth).map(i=>i.src)"))
            RANK = "[...document.querySelectorAll('li')].find(l=>l.innerText.includes('Northwind')).querySelector('.average').ariaLabel"
            pick = lambda v: a.js(f"(e=>{{e.value='{v}';e.dispatchEvent(new Event('change'))}})(document.getElementById('rank-view'))")
            ok("average by default", await a.js(RANK) == "Average map rank: Legendary Eagle. 4 maps", await a.js(RANK))
            await pick("top"); ok("top rank", await a.js(RANK) == "Top map rank: Legendary Eagle Master. Office", await a.js(RANK))
            await pick("map:Inferno"); ok("map never played", await a.js(RANK) == "Inferno rank: No rank. Not played", await a.js(RANK))
            await pick("map:Mirage"); ok("one map", await a.js(RANK) == "Mirage rank: Legendary Eagle. 61 wins", await a.js(RANK)); await a.shot("one-map.png")
            await pick("average")
            ok("no search box for a short list", await a.js("$('search').hidden"))
            await a.js("window.real=rows; rows=[...rows,...rows.slice(0,4).map((r,i)=>({...r,id:'x'+i,name:'extra_'+i,alias:null,tags:[]}))]; render()")
            find = lambda t: a.js(f"(s=>{{s.focus();s.value='{t}';s.dispatchEvent(new Event('input'));return [...document.querySelectorAll('#list .alias')].map(e=>e.textContent).join()}})($('search'))")
            found = [await find(t) for t in ("  TUESDAY ", "main_acc", "red tru", "team lent", "extra_", "zzz")]
            ok("search by alias, name and tag", found == ["Tuesday team", "Northwind", "Tuesday team", "Tuesday team", "extra_2,extra_3,extra_0,extra_1", ""], found)
            ok("says when nothing matches", await a.js("!$('no-match').hidden && document.activeElement.id==='search'"))
            await find(""); await a.shot("search.png")
            await a.js("document.activeElement.blur()"); await a.cmd("Input.dispatchKeyEvent", type="keyDown", modifiers=2, key="f", code="KeyF", windowsVirtualKeyCode=70)
            ok("Ctrl+F jumps to search", await a.js("document.activeElement.id==='search'"))
            await find("main_acc"); await a.js("rows=real; render()")
            ok("short again: search gone and cleared", await a.js("$('search').hidden && document.querySelectorAll('#list li').length===rows.length"))
            li = "[...document.querySelectorAll('li')].find(l=>l.innerText.includes('Tuesday team'))"; src = li + ".querySelector('.avatar').src.slice(0,14)"
            x, y = await a.js(f"(r=>[r.x+300,r.y+r.height/2])({li}.getBoundingClientRect())")
            ok("avatar still at first", await a.js(src) == "data:image/svg")
            await a.cmd("Input.dispatchMouseEvent", type="mouseMoved", x=x, y=y)
            ok("animated avatar plays on hover", await a.until(f"{src}==='data:image/gif' && {li}.querySelector('.avatar').naturalWidth===1", 3), await a.js(src))
            await a.cmd("Input.dispatchMouseEvent", type="mouseMoved", x=5, y=5)
            ok("and stops after", await a.until(f"{src}==='data:image/svg'", 3))
            await a.js("document.querySelector('li:nth-child(2) .average').focus()")
            ok("map card", "Office" in await a.js("pop.innerText") and "1 unranked map" in await a.js("pop.innerText") and not await a.js("pop.hidden")); await asyncio.sleep(.5); await a.shot("list.png")
            await a.js("[...document.querySelectorAll('li')].at(-3).querySelector('.status').focus()"); ok("short reason in the row", await a.js("[...document.querySelectorAll('li')].at(-3).querySelector('.why').textContent")=="Abandoned"); ok("cooldown card", "level 3. Likely reason: abandoned the last match" in await a.js("pop.innerText")); await a.js("document.activeElement.blur()")
            await a.js("[...document.querySelectorAll('li')].at(-3).querySelector('.add-tag').click()")
            await a.js("document.querySelector('#tag-choices .tag').click()"); ok("ready-made tag", await a.until("[...document.querySelectorAll('li')].at(-3).querySelector('.tag')?.textContent==='Red Trust'", 3))
            await a.js("document.getElementById('tag-name').value='My <i>own</i>'; document.querySelectorAll('#tag-colors input')[4].click(); document.getElementById('new-tag').requestSubmit()")
            ok("own tag", await a.until("[...document.querySelectorAll('li')].at(-3).querySelectorAll('.tag').length===2", 3)); await a.shot("tags.png")
            await a.js("document.getElementById('tags').close(); [...document.querySelectorAll('#filters button')].find(b=>b.textContent==='Red Trust').click()")
            ok("clicked filter keeps focus and is the only one on", await a.js("(b=>{b.focus();b.click();return document.activeElement===b && [...document.querySelectorAll('#filters [aria-pressed=true]')].map(x=>x.textContent).join()==='Red Trust'})([...document.querySelectorAll('#filters button')].find(b=>b.textContent==='Red Trust'))"))
            ok("filter by tag", len(await a.js(NAMES)) == 2, await a.js(NAMES)); await a.js("document.querySelector('#filters button').click()")
            await a.js("[...document.querySelectorAll('li')].find(l=>l.innerText.includes('fake_unknown')).querySelector('.remove').click()")
            ok("remove asks first", await a.js("document.querySelectorAll('li').length===9 && !!document.querySelector('.danger')"))
            await a.js("document.querySelector('.danger').click()")
            ok("remove works", await a.until("document.querySelectorAll('li').length===8", 3))
            await a.js("document.getElementById('check-all').click()")
            ok("check all shows progress", "Checking…" in await a.js(STATUS))
            ok("failed checks explained", await a.until("document.querySelectorAll('.failure').length===8 && [...document.querySelectorAll('.failure')].every(e=>e.textContent.includes('log in again'))"), await a.js("document.body.innerText"))
            await pick("top")
            s = await a.js(STATUS); ok("failed check keeps countdown and ban", s[-3].startswith("22:") and s[-1] == "VAC banned" and "Check failed" in s, s); await a.shot("failed.png")
            await a.js("[...document.querySelectorAll('li')].at(-3).querySelector('.check').click()")
            ok("expired session offers login", await a.js("document.getElementById('login').open && user.value==='main_account' && document.activeElement.id==='password'")); errs = a.errors
        async with App(d) as a:
            ok("rank choice survives restart", await a.js("document.getElementById('rank-view').value") == "top")
            ok("tags survive restart", await a.js("[...document.querySelectorAll('li')].find(l=>l.innerText.includes('main_account')).querySelectorAll('.tag').length") == 2)
            ROW = "[...document.querySelectorAll('li')].find(l=>l.innerText.includes('main_account'))"
            DEL = lambda n: f"[...document.querySelectorAll('.choice')].find(c=>c.innerText.includes('{n}')).querySelector('.delete').click()"
            await a.js(ROW + ".querySelector('.add-tag').click()")
            await a.js("[...document.querySelectorAll('.choice .tag')].find(t=>t.textContent.includes('own')).click()")
            ok("switched-off tag stays in the list", await a.until(ROW + ".querySelectorAll('.tag').length===1", 3) and await a.js("document.querySelectorAll('.choice').length") == 3)
            await a.js(DEL("own")); ok("unused tag deletes at once", await a.until("document.querySelectorAll('.choice').length===2", 3))
            await a.js(DEL("Red Trust")); ok("used tag asks first", await a.js("!document.getElementById('tag-confirm').hidden && document.querySelector('#tag-confirm p').textContent") == "Delete \u201cRed Trust\u201d? 2 accounts have it.", await a.js("document.querySelector('#tag-confirm p').textContent")); await a.shot("tag-delete.png")
            await a.js("document.getElementById('delete-tag').click()")
            ok("deleted everywhere", await a.until("document.querySelectorAll('.choice').length===1 && ![...document.querySelectorAll('#list .tag, #filters button')].some(t=>t.textContent==='Red Trust')", 3))
        async with App(d) as a:
            await a.js("document.querySelector('.add-tag').click()"); ok("deleted tag stays gone", await a.js("[...document.querySelectorAll('.choice .tag')].map(t=>t.textContent).join()") == "Lent out")
            errs += a.errors
        ok("no page errors (list)", not errs, errs)
    print("failures:", fails)
if __name__ == "__main__": asyncio.run(main()); sys.exit(bool(fails))
