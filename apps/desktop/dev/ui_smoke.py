"""Drives the real UI in Chromium against the mock backend, checks behaviour and takes screenshots."""
import subprocess, sys, time, pathlib
from playwright.sync_api import sync_playwright

root = pathlib.Path(__file__).resolve().parent
src = root.parent / "src"
out = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/shots"); out.mkdir(parents=True, exist_ok=True)
server = subprocess.Popen([sys.executable, "-m", "http.server", "8777", "--bind", "127.0.0.1", "-d", str(src)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(0.8)
errors = []

def new_page(b, w, h, scheme, missing=False):
    ctx = b.new_context(viewport={"width": w, "height": h}, color_scheme=scheme, permissions=["clipboard-read", "clipboard-write"])
    if missing:
        ctx.add_init_script("window.__toolsMissing = true;")
    ctx.add_init_script(path=str(root / "mock-tauri.js"))
    page = ctx.new_page()
    page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("dialog", lambda d: d.accept())
    page.goto("http://127.0.0.1:8777/index.html")
    return page

def add_link(page, url, later=False, key=True):
    if key:
        page.keyboard.press("Control+n")
    else:
        page.click("#fab")
    page.wait_for_selector("#add-url")
    page.fill("#add-url", url)
    page.click("#add-ok")
    page.wait_for_selector("#btn-start")
    page.click("#btn-later" if later else "#btn-start")
    page.wait_for_selector("#dlg-add:not([open])", state="attached")

def close_dialog(page, sel):
    page.evaluate(f"document.querySelector('{sel}').open && document.querySelector('{sel}').close()")

try:
    with sync_playwright() as p:
        b = p.chromium.launch()

        # ================= desktop (IDM layout), light, tools missing -> auto install
        page = new_page(b, 1180, 760, "light", missing=True)
        page.wait_for_selector("#empty:not([hidden])")
        # The Windows UI is only the IDM-style layout (the Android and Windows UIs were split; there is no layout switch
        # and no `data-ui`, which jsdom_smoke.mjs and apps/android/dev/split_check.mjs assert). The contract is the
        # real structure: menu bar, toolbar and category tree.
        assert page.get_attribute("html", "dir") == "rtl" and page.get_attribute("html", "data-ui") is None
        assert all(page.locator(sel).is_visible() for sel in ("#menubar", "#toolbar", "#tree")), "IDM layout is missing"
        page.wait_for_selector(".ring-spin")
        page.wait_for_selector("#banner[hidden]", state="attached", timeout=15000)
        page.wait_for_timeout(2200); page.screenshot(path=out / "01-empty-light.png")
        page.keyboard.press("Control+n"); page.fill("#add-url", "https://www.instagram.com/reel/ABC/?igsh=x"); page.click("#add-ok")
        page.wait_for_selector(".opt"); assert page.locator(".opt").count() == 4
        page.screenshot(path=out / "02-quality.png"); page.click("#btn-start"); page.wait_for_selector(".row")
        page.wait_for_selector("#dlg-add:not([open])", state="attached")
        for u in ["setup.exe", "project.zip", "report.pdf"]:
            add_link(page, "https://example.com/" + u)
        add_link(page, "https://example.com/podcast.mp3", later=True)
        page.wait_for_function("document.querySelectorAll('.row').length === 5"); page.wait_for_timeout(1800)
        page.screenshot(path=out / "03-queue-light.png")

        # categories / search / sort / duplicate policy
        page.click('.node[data-id="compressed"]'); page.wait_for_timeout(300); assert page.locator(".row").count() == 1
        page.click('.node[data-id="all"]'); page.fill("#search", "podcast"); page.wait_for_timeout(300); assert page.locator(".row").count() == 1
        page.fill("#search", ""); page.wait_for_timeout(300)
        page.click('.th[data-key="name"]'); assert page.get_attribute('.th[data-key="name"]', "data-sort") == "asc"
        n = page.locator(".row").count()
        page.keyboard.press("Control+n"); page.fill("#add-url", "https://example.com/setup.exe"); page.click("#add-ok")
        page.wait_for_selector("#btn-start"); close_dialog(page, "#dlg-add")
        # a link that is already in the list is warned about, in the app's own dialog
        page.evaluate("window.__duplicates = () => [{ reason: 'same_link', task_id: 't1', name: 'setup.exe', path: 'C:/Downloads/setup.exe', status: 'paused' }]")
        page.wait_for_timeout(300)
        page.keyboard.press("Control+n"); page.fill("#add-url", "https://example.com/setup.exe"); page.click("#add-ok")
        page.wait_for_selector("dialog.ask[open]"); page.wait_for_timeout(500); page.screenshot(path=out / "03b-duplicate.png")
        page.click('dialog.ask [data-v="add"]'); page.wait_for_selector("#btn-start"); close_dialog(page, "#dlg-add")
        page.evaluate("window.__duplicates = null")

        # shortcuts: F1 help, remap, Ctrl+Shift+D theme toggle
        page.keyboard.press("F1"); page.wait_for_selector("#keys-list kbd"); page.screenshot(path=out / "04-shortcuts.png")
        page.click('[data-rec="batch"]'); page.keyboard.press("Control+Shift+B"); page.wait_for_selector('[data-kbd="batch"]:has-text("Ctrl+Shift+B")')
        page.click("#keys-close"); page.wait_for_selector("#dlg-keys:not([open])", state="attached")
        page.keyboard.press("Control+Shift+B"); page.wait_for_selector("#batch-text"); close_dialog(page, "#dlg-batch")
        page.wait_for_timeout(300)
        page.keyboard.press("Control+Shift+D"); page.wait_for_function("document.documentElement.dataset.theme === 'dark'", timeout=5000)
        page.wait_for_timeout(900)

        # one card, one control (no separate details window), context menu, scheduler, speed popover
        add_link(page, "https://example.com/another.zip")
        page.click('.row[data-status="downloading"] .bar'); page.wait_for_selector('.row[data-status="paused"]')
        assert page.locator("#dlg-status").count() == 0
        page.click(".row >> nth=0", button="right"); page.wait_for_selector("#ctx:not([hidden])"); page.keyboard.press("Escape")
        page.keyboard.press("Control+t"); page.wait_for_selector("#sc-add"); page.click("#sc-add"); page.wait_for_selector("#sc-save"); page.click("#sc-save")
        page.wait_for_selector(".sched-row"); page.click("#sc-close"); page.wait_for_selector("#dlg-sched:not([open])", state="attached")
        page.keyboard.press("Control+l"); page.wait_for_selector("#pop:not([hidden])"); page.click('#pop [data-v="512"]')
        page.wait_for_function("document.querySelector('#sb-limit').textContent.trim().length > 0")

        # options: every tab renders, animation toggles change the document, proxy/UA/category fields save
        page.keyboard.press("Control+,"); page.wait_for_selector(".opts-nav")
        for tab in ["general", "anim", "saveto", "conn", "net", "dl", "sites", "browser", "keys", "security", "tools", "about"]:
            page.click(f'.opts-nav [data-tab="{tab}"]'); page.wait_for_timeout(120)
            assert page.locator("#opts-pane").inner_text().strip(), tab
        page.click('.opts-nav [data-tab="anim"]'); page.wait_for_timeout(500); page.screenshot(path=out / "05-animations.png")
        page.click('[data-seg="fxp"] [data-v="off"]')
        assert page.evaluate("[...['Ui','Progress','Bg','Done','Theme']].map(k=>document.documentElement.dataset['fx'+k]).join('')") == "00000"
        page.click('[data-seg="fxp"] [data-v="full"]')
        assert page.evaluate("[...['Ui','Progress','Bg','Done','Theme']].map(k=>document.documentElement.dataset['fx'+k]).join('')") == "11111"
        page.click("#fx-done"); assert page.evaluate("document.documentElement.dataset.fxDone") == "0"   # single group off

        # advanced connection options
        page.click('.opts-nav [data-tab="conn"]'); page.fill("#o-ctimeout", "40"); page.press("#o-ctimeout", "Tab"); page.select_option("#o-chunk", "1024"); page.click("#o-split")
        assert page.evaluate("window.__settings.connect_timeout_secs") == 40 and page.evaluate("window.__settings.chunk_kb") == 1024 and page.evaluate("window.__settings.dynamic_split") is False
        page.click("#o-split")
        # browser integration tab
        page.click('.opts-nav [data-tab="browser"]'); page.wait_for_selector("#br-status .tool-line")
        page.fill("#o-br-excl", "Bank.Example\nshop.test"); page.press("#o-br-excl", "Tab")
        assert page.evaluate("window.__settings.browser.excluded_hosts.length") == 2
        page.click("#o-br-ext-reset"); page.wait_for_timeout(150); assert "7z" in page.input_value("#o-br-ext")
        page.click("#o-br-cap"); assert page.evaluate("window.__settings.browser.capture") is False; page.click("#o-br-cap")
        page.click("#o-br-repair"); page.wait_for_timeout(150); assert page.locator("#br-status .tool-line").count() == 4
        page.click("#o-br-chrome"); page.wait_for_timeout(100); assert page.evaluate("window.__exported") == "chrome"
        page.screenshot(path=out / "15-browser-settings.png")
        page.click('.opts-nav [data-tab="conn"]'); page.select_option("#o-conn", "32"); page.select_option("#o-retry", "10")
        page.click('.opts-nav [data-tab="net"]'); page.fill("#o-proxy", "socks5://127.0.0.1:1080"); page.press("#o-proxy", "Tab")
        page.wait_for_function("window.__settings && window.__settings.proxy === 'socks5://127.0.0.1:1080'")
        page.click('.opts-nav [data-tab="general"]'); page.select_option("#o-zoom", "110"); page.wait_for_timeout(200)
        assert page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--zoom').trim()") == "1.1"
        page.select_option("#o-zoom", "100")
        page.click('.opts-nav [data-tab="tools"]'); page.wait_for_selector(".tool-line"); page.wait_for_timeout(600); page.screenshot(path=out / "06-options-tools.png")
        page.click('.opts-nav [data-tab="general"]'); page.click('[data-seg="theme"] [data-v="light"]')
        page.wait_for_function("document.documentElement.dataset.theme === 'light'", timeout=5000)
        close_dialog(page, "#dlg-opts")

        # a download request arriving from the browser extension: question window, start, cancel, expired
        ask = {"token": "h1", "url": "https://files.example/big.zip", "name": "big.zip", "size": 250_000_000, "mime": "application/zip", "host": "files.example", "resumable": True, "dir": "C:\\Users\\me\\Downloads\\Nova"}
        page.evaluate("(p) => window.__emit('handoff-ask', p)", ask)
        page.wait_for_selector("#dlg-handoff[open] #hf-name"); assert page.input_value("#hf-name") == "big.zip"
        page.screenshot(path=out / "16-browser-download.png")
        page.fill("#hf-name", "renamed.zip"); page.click("#hf-start")
        page.wait_for_function("window.__accepted && window.__accepted.name === 'renamed.zip'")
        page.wait_for_selector("#dlg-handoff:not([open])", state="attached")
        page.evaluate("(p) => window.__emit('handoff-ask', p)", {**ask, "token": "h2"})
        page.wait_for_selector("#dlg-handoff[open] #hf-cancel"); page.click("#hf-cancel")
        page.wait_for_function("window.__dismissed === 'h2'")
        page.evaluate("(p) => { window.__emit('handoff-ask', p); window.__emit('handoff-ask', { ...p, token: 'h3', name: 'second.iso' }); }", {**ask, "token": "stale"})
        page.wait_for_selector("#dlg-handoff[open] #hf-start"); page.click("#hf-start")       # stale token -> error toast, next question follows
        page.wait_for_selector(".toast.err"); page.wait_for_function("document.querySelector('#hf-name') && document.querySelector('#hf-name').value === 'second.iso'", timeout=4000)
        page.click("#hf-cancel"); page.wait_for_selector("#dlg-handoff:not([open])", state="attached")

        # dark must be pure black and neutral
        page.keyboard.press("Control+Shift+D"); page.wait_for_function("document.documentElement.dataset.theme === 'dark'", timeout=5000); page.wait_for_timeout(900)
        bg = page.evaluate("getComputedStyle(document.body).backgroundColor"); surf = page.evaluate("getComputedStyle(document.querySelector('.main')).backgroundColor")
        assert bg == "rgb(0, 0, 0)", bg
        r, g, bb = [int(x) for x in surf[4:-1].split(",")[:3]]
        assert r == g == bb, surf
        page.screenshot(path=out / "07-queue-dark.png")
        page.click('#menubar button:has-text("نمایش")'); page.click('#ctx button:has-text("English")')
        page.wait_for_function("document.documentElement.dir === 'ltr'"); page.wait_for_timeout(500); page.screenshot(path=out / "08-english-dark.png")

        # risky file asks first (mock raises risky_file once)
        page.evaluate("window.__riskyOnce = true")
        page.dblclick('.row:has-text("setup-2.4.1.exe")'); page.wait_for_selector("dialog.ask[open]")
        assert page.evaluate("window.__openedRisky !== true"), "opened before the person agreed"
        page.click('dialog.ask [data-v="yes"]'); page.wait_for_timeout(300)
        assert page.evaluate("window.__openedRisky === true")
        assert page.evaluate("window.__nativeConfirms === 0"), "window.confirm was used"
        page.close()

        # ================= a narrow window stays the Windows layout
        page = new_page(b, 412, 892, "light")
        assert page.locator("#m-nav, #m-head, .m-fab").count() == 0
        assert page.locator("#menubar").is_visible()
        page.close()
        b.close()
    real = [e for e in errors if "favicon" not in e]
    assert not real, real
    print("UI smoke OK;", len(list(out.glob('*.png'))), "screenshots in", out)
finally:
    server.terminate()
