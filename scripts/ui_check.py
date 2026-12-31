"""Checks of the interface in a headless browser, against a small fake backend.

Usage: npx vite build && python scripts/ui_check.py [dist folder]
Needs: pip install playwright, and Chrome or Edge.
"""
import base64
import datetime
import functools
import hashlib
import http.server
import json
import pathlib
import re
import sys
import threading

from playwright.sync_api import sync_playwright

CONFIG = pathlib.Path(__file__).parent.parent / "src-tauri" / "tauri.conf.json"
DIST = sys.argv[1] if len(sys.argv) > 1 else str(pathlib.Path(__file__).parent.parent / "dist")

FAKE = r"""
(() => {
  document.addEventListener("securitypolicyviolation", (e) => console.error("POLICY", e.effectiveDirective, e.blockedURI));
  const callbacks = {}, listeners = {}, calls = [];
  let next = 1, gifFails = false, searchDelay = 0, deleteDelay = 0, settingsDelays = [], countDelays = [];
  const item = (id, type, text, pinned = false) => ({
    id, contentType: type, content: text, preview: text.slice(0, 120), isPinned: pinned,
    createdAt: new Date(Date.now() - id * 60000).toISOString(),
    sourceApp: null, width: null, height: null, contentLength: text.length, contentTruncated: false });
  const options = window.fakeOptions ?? {};
  const picture = "data:image/svg+xml," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><rect width="640" height="360" fill="#4a7f8c"/><circle cx="430" cy="130" r="60" fill="#f2c879"/><path d="M0 360 220 150 400 360Z" fill="#23404a"/></svg>');
  const apps = ["chrome.exe", "Code.exe", "Discord.exe"];
  const mixed = (i) => {
    const kind = i % 6;
    const base = kind === 2 ? { ...item(i, "screenshot", ""), preview: picture, width: 640, height: 360 }
      : kind === 4 ? { ...item(i, "text", `long ${i} ` + "words ".repeat(700)), contentTruncated: true, contentLength: 9000 }
      : kind === 5 ? item(i, "link", `https://example.com/${i}`) : item(i, "text", `clip ${i}`, i === 1);
    return { ...base, sourceApp: apps[Math.floor(i / 8) % 3] };
  };
  let items = options.mixed ? Array.from({ length: 700 }, (_, i) => mixed(i + 1)) : Array.from({ length: 700 }, (_, i) =>
    i % 10 === 5 ? item(i + 1, "link", `https://example.com/${i + 1}`) : item(i + 1, "text", `clip ${i + 1}`));
  if (options.dates) items = options.dates.map((at, i) => ({ ...item(i + 1, "text", `clip ${i + 1}`), createdAt: at }));
  const inTab = (i, c) => !c || c === "all" || (c === "links" ? i.contentType === "link" : c === "text" ? i.contentType === "text" : false);
  const find = (q) => items.filter((i) => !q || i.content.includes(q));
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const commands = {
    list_items: async ({ category, query, limit, after }) => {
      if (options.slowList) await sleep(options.slowList);
      const found = find(query).filter((i) => inTab(i, category));
      const from = after ? found.findIndex((i) => i.createdAt < after.createdAt) : 0;
      return from < 0 ? [] : found.slice(from, from + limit); },
    library_size: () => 201_000_000,
    search_clipboard: async ({ query, limit }) => { const found = find(query).slice(0, limit ?? 25); await sleep(searchDelay); return found; },
    category_counts: async () => { const n = items.length; await sleep(countDelays.shift() ?? 0);
      return [["all", n], ["links", 70], ["text", 630]]; },
    delete_item: async ({ id }) => { await sleep(deleteDelay); if (window.fake.failDelete) throw window.fake.failDelete;
      window.fake.deleted = [items.find((i) => i.id === id), items]; items = items.filter((i) => i.id !== id); },
    undo_delete_item: ({ id }) => { if (window.fake.tooLate || window.fake.deleted?.[0]?.id !== id) return false;
      items = window.fake.deleted[1]; window.fake.deleted = null; return true; },
    get_settings: () => ({ directPasteEnabled: true, klipyApiKey: "x", ...options.settings }),
    update_settings: async ({ settings }) => { const wait = settingsDelays.shift() ?? 0;
      if (wait) await sleep(wait); window.fake.saved = settings; return settings; },
    update_vault_image: () => window.fake.original ?? "replaced",
    get_item: ({ id }) => { const it = items.find((i) => i.id === id); return it && { ...it, contentTruncated: false,
      content: it.contentTruncated ? it.content + "THE END" : it.content }; },
    app_status: () => ({ replay: { enabled: true, running: true, bufferedSecs: 60, targetSecs: 60, error: null, encoder: "NVENC" },
      recording: { state: "idle", elapsedMs: 0, format: null }, clipboard: { paused: false } }),
    window_ready: () => options.missed ?? null,
    library_drawn: () => { window.fake.shownWith = window.painted; },
    vault_status: () => ({ locked: !!options.locked, enabled: !!options.locked }),
    paste_target_info: () => ({ name: "Notepad", title: "Untitled" }),
    paste_item: () => ({ pasted: true, fallbackCopy: false }),
    transform_options: () => options.transforms ?? [],
    get_clipboard_paused: () => false,
    ffmpeg_status: () => ({ own: false, canInstall: true, version: "9.1", bytes: 119467219, received: null, path: null, ...window.fake.ffmpeg }),
    install_ffmpeg: async () => {
      window.fake.ffmpeg = { received: 60000000 };
      await sleep(900);
      window.fake.ffmpeg = window.fake.failFfmpeg ? {} : { path: "C:/tools/ffmpeg.exe", own: true };
      if (window.fake.failFfmpeg) throw window.fake.failFfmpeg;
    },
    klipy_gifs: async ({ page }) => { await sleep(60); return gifs(page); },
  };
  const gifs = (page) => {
    if (gifFails && page > 1) throw "offline";
    return { hasNext: true, items: Array.from({ length: 6 }, (_, i) => ({ id: `${page}-${i}`, slug: `g${page}${i}`,
      title: `gif ${page}-${i}`, previewUrl: "data:,", gifUrl: "data:,", width: 200, height: 40 })) };
  };
  window.fake = {
    calls, setSettingsDelays: (ms) => (settingsDelays = ms), setCountDelays: (ms) => (countDelays = ms), setSearchDelay: (ms) => (searchDelay = ms), setDeleteDelay: (ms) => (deleteDelay = ms), failGifs: (on) => (gifFails = on),
    count: (name) => calls.filter((c) => c.cmd.includes(name)).length,
    emit: (event, payload) => (listeners[event] ?? []).forEach((id) => callbacks[id]?.({ event, id, payload })),
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    transformCallback: (fn) => { callbacks[next] = fn; return next++; },
    unregisterCallback: (id) => delete callbacks[id],
    convertFileSrc: (p) => p,
    invoke: async (cmd, args = {}) => {
      calls.push({ cmd, args: JSON.parse(JSON.stringify(args ?? {})) });
      if (cmd === "plugin:event|listen") { (listeners[args.event] ??= []).push(args.handler); return args.handler; }
      if (cmd === "plugin:event|emit_to") { window.fake.emit(args.event, args.payload); return null; }
      if (commands[cmd]) return commands[cmd](args);
      return null;
    },
  };
})();
"""

results = []


def check(name, ok, detail=""):
    results.append(ok)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  ({detail})" if detail != "" else ""))


def content_policy():
    """What Tauri will send with every page: the policy plus a hash for each script in index.html."""
    csp = json.loads(CONFIG.read_text("utf-8"))["app"]["security"]["csp"] or {}
    html = pathlib.Path(DIST, "index.html").read_text("utf-8")
    hashes = ["'sha256-%s'" % base64.b64encode(hashlib.sha256(s.encode()).digest()).decode()
              for s in re.findall(r"<script>(.*?)</script>", html, re.S)]
    return "; ".join(f"{name} {value}" + (" " + " ".join(hashes) if name == "script-src" else "") for name, value in csp.items())


class Quiet(http.server.SimpleHTTPRequestHandler):
    def end_headers(self):
        if self.path.startswith("/index.html"):
            self.send_header("Content-Security-Policy", content_policy())
        super().end_headers()

    def log_message(self, *args):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=DIST))
threading.Thread(target=server.serve_forever, daemon=True).start()
URL = f"http://127.0.0.1:{server.server_port}/index.html"

with sync_playwright() as p:
    try:
        browser = p.chromium.launch(channel="chrome")
    except Exception:
        browser = p.chromium.launch(channel="msedge")

    blocked = []

    def open_page(query="", settings=None, mixed=False, missed=None, locked=False, transforms=[], slowList=0, dates=None, **options):
        page = browser.new_page(viewport={"width": 1000, "height": 700}, **options)
        page.on("console", lambda m: blocked.append(m.text) if m.text.startswith("POLICY") else None)
        page.on("pageerror", lambda e: print("      page error:", str(e)[:200]))
        page.add_init_script(f"window.fakeOptions = {json.dumps({'settings': settings or {}, 'mixed': mixed, 'missed': missed, 'locked': locked, 'transforms': transforms, 'slowList': slowList, 'dates': dates})}")
        page.add_init_script(FAKE)
        page.goto(URL + query)
        page.wait_for_timeout(700)
        # A slow computer may still be drawing
        page.evaluate("new Promise((done) => requestIdleCallback(done, { timeout: 10000 }))")
        page.set_default_timeout(15000)
        return page

    # Popup: type and press Enter before the search has answered
    page = open_page("?view=palette")
    page.evaluate("fake.setSearchDelay(150)")
    page.keyboard.type("clip 432")
    page.keyboard.press("Enter")
    page.wait_for_timeout(900)
    pasted = page.evaluate("fake.calls.filter(c => c.cmd === 'paste_item').map(c => c.args.id)")
    check("popup: quick type and Enter pastes the match", pasted == [432], pasted)
    page.keyboard.type("0000")
    page.keyboard.press("Enter")
    page.wait_for_timeout(700)
    check("popup: Enter with no match pastes nothing",
          page.evaluate("fake.count('paste_item')") == len(pasted))
    page.close()

    # Popup: many clips at a glance, with the numbers that paste them
    page = open_page("?view=palette", mixed=True)
    page.set_viewport_size({"width": 1280, "height": 720})
    page.wait_for_timeout(300)
    whole = page.evaluate("""() => { const rows = [...document.querySelectorAll('[data-index]')]; const box = rows[0].closest('.overflow-y-auto').getBoundingClientRect();
      return rows.filter(r => r.getBoundingClientRect().bottom <= box.bottom + 1).length; }""")
    check("popup: shows at least 6 clips without scrolling", whole >= 6, whole)
    page.keyboard.press("Control+3")
    page.keyboard.press("Alt+4")
    page.wait_for_timeout(300)
    got = page.evaluate("fake.calls.filter(c => c.cmd === 'paste_item').map(c => c.args.id)")
    check("popup: Ctrl or Alt with a number pastes that clip", got == [3, 4], got)
    page.close()

    # GIF tab: a failed next page is not retried on its own
    page = open_page("?view=palette")
    page.evaluate("fake.failGifs(true)")
    page.locator("[aria-label*=GIF i], [title*=GIF i]").first.click()
    page.wait_for_timeout(1500)
    gif_calls = "fake.calls.filter(c => c.cmd === 'klipy_gifs').length"
    first = page.evaluate(gif_calls)
    page.wait_for_timeout(1500)
    second = page.evaluate(gif_calls)
    check("gifs: a failed page is not retried by itself", 0 < first == second and first < 6, f"{first} then {second}")
    check("gifs: loaded gifs stay visible after a failure", page.locator("[data-pick-index]").count() == 6)
    page.evaluate("fake.failGifs(false)")
    if page.get_by_text("Retry").count():
        page.get_by_text("Retry").first.click()
    page.wait_for_timeout(800)
    check("gifs: Retry loads the next page", page.locator("[data-pick-index]").count() > 6)
    page.close()

    # Library: everything can be reached by scrolling
    page = open_page()
    box = page.get_by_role("listbox", name="Clipboard history")
    for _ in range(30):
        box.evaluate("e => e.scrollTo(0, e.scrollHeight)")
        page.wait_for_timeout(60)
    check("library: scrolling reaches the oldest of 700 clips", page.get_by_text("clip 700", exact=True).count() > 0)
    page.wait_for_timeout(300)
    most = page.evaluate("Math.max(...fake.calls.filter(c => c.cmd === 'list_items').map(c => c.args.limit))")
    check("library: scrolling asks only for what comes next", most == 200, most)
    before = page.evaluate("fake.count('list_items')")
    page.wait_for_timeout(600)
    check("library: loading stops at the end", page.evaluate("fake.count('list_items')") == before, before)
    page.close()

    # The library stays hidden until it has something to show
    drawn = "fake.calls.filter((c) => c.cmd === 'library_drawn').length"
    page = open_page(slowList=1500)
    # what the last frame on screen had, which is what a window shows when it opens
    page.evaluate("""(() => { let next = ""; const frame = () => { window.painted = next; next = document.body.innerText; requestAnimationFrame(frame); }; frame(); })()""")
    check("library: does not say it is empty while its clips load", page.get_by_text("Your library is empty").count() == 0)
    check("library: not shown while its clips load", page.get_by_text("clip 1", exact=True).count() == 0
          and page.evaluate(drawn) == 0, page.evaluate(drawn))
    page.get_by_text("clip 1", exact=True).first.wait_for()
    page.wait_for_timeout(100)
    check("library: shown once its clips are there", page.evaluate(drawn) == 1, page.evaluate(drawn))
    first = page.evaluate("fake.shownWith ?? ''")
    check("library: opens with its clips and their number painted", "clip 1" in first and "700" in first)
    page.close()
    page = open_page(locked=True, slowList=60000)
    page.wait_for_timeout(300)
    check("library: shown when it asks for the password", page.evaluate(drawn) == 1, page.evaluate(drawn))
    page.close()

    # A window that breaks says so, or gets out of the way
    def broken_window(query, chunk, times=1):
        page = browser.new_page(viewport={"width": 1000, "height": 700})
        page.add_init_script("window.fakeOptions = {}")
        page.add_init_script(FAKE)
        # Broken for whole page loads: a slow browser asks for the part twice in one load
        loads = [0]
        def document(route):
            loads[0] += 1
            route.continue_()
        def part(route):
            route.abort() if loads[0] <= times else route.continue_()
        page.route(re.compile("/index[.]html"), document)
        page.route(re.compile(f"/assets/{chunk}-[^/]*[.]js"), part)
        asked = []
        page.expose_function("fakeAsked", lambda cmd: asked.append(cmd))
        page.add_init_script("""(() => { const real = window.__TAURI_INTERNALS__.invoke;
          window.__TAURI_INTERNALS__.invoke = (cmd, ...rest) => { window.fakeAsked(cmd); return real(cmd, ...rest); }; })()""")
        page.goto(URL + query)
        page.wait_for_timeout(1200)
        return page, asked

    page, asked = broken_window("", "App")
    check("broken library: says what happened", page.get_by_role("alert").count() == 1)
    check("broken library: is shown", "library_drawn" in asked)
    page.get_by_role("button", name="Reload").click(timeout=2000)
    page.wait_for_timeout(1200)
    check("broken library: Reload brings it back", page.get_by_text("clip 1", exact=True).count() > 0)
    page.close()
    page, _ = broken_window("?view=video-editor", "VideoEditorPage")
    check("broken video editor: says what happened and can be closed",
          page.get_by_role("alert").count() == 1 and page.get_by_role("button", name="Close").count() == 1)
    page.close()
    page, asked = broken_window("?mode=snip", "SnipPage")
    check("broken area picker: does not stay over the screen", "close_snipper" in asked, asked)
    check("broken area picker: loads again by itself", page.locator("#root > *").count() > 0 and page.get_by_role("alert").count() == 0)
    page.close()
    page, asked = broken_window("?view=palette", "CommandPalettePage", 99)
    check("broken popup: does not reload over and over", 1 <= asked.count("hide_command_palette") <= 3, asked.count("hide_command_palette"))
    page.close()

    # How many clips to keep
    page = open_page(settings={"maxHistory": 650})
    page.get_by_role("button", name="Settings").first.click()
    slider = page.get_by_role("slider", name="Clips to keep")
    check("history: a limit from an older version is kept", slider.get_attribute("aria-valuetext") == "650 clips", slider.get_attribute("aria-valuetext"))
    check("history: shows what the library takes", page.get_by_text("uses 192 MB").count() == 1)
    slider.focus()
    page.keyboard.press("End")
    page.wait_for_timeout(200)
    check("history: up to 100,000 clips", re.sub(r"\D", "", slider.get_attribute("aria-valuetext")) == "100000", slider.get_attribute("aria-valuetext"))
    page.close()

    # The three views
    def chosen(page):
        it = page.locator("[role=option][aria-selected=true]")
        return int(it.first.get_attribute("data-id") or 0) if it.count() else None

    page = open_page(mixed=True)
    preview = page.get_by_role("region", name="Preview")
    check("views: Split is the default and shows a preview", preview.count() == 1)
    if preview.count():
        page.locator("[data-id='4']").click()
        page.wait_for_timeout(300)
        check("split: the preview loads the whole text", "THE END" in preview.inner_text())
        page.keyboard.press("ArrowDown")
        page.wait_for_timeout(200)
        check("split: Down moves the preview along", chosen(page) == 5 and "example.com/5" in preview.inner_text(), chosen(page))
        page.locator("[data-id='3']").click()
        preview.get_by_role("button", name="Edit").click()
        page.keyboard.press("Control+A")
        page.keyboard.type("changed")
        page.keyboard.press("Control+Enter")
        page.wait_for_timeout(200)
        edits = page.evaluate("fake.calls.filter(c => c.cmd === 'update_clipboard_item').map(c => [c.args.id, c.args.content])")
        check("split: a text can be edited in the preview", edits == [[3, "changed"]], edits)
        page.locator("[data-id='2']").click()
        preview.get_by_role("button", name="Remove").click()
        page.wait_for_timeout(300)
        check("split: Remove takes the clip away", page.locator("[data-id='2']").count() == 0)
    page.close()

    for name in ("Wall", "Timeline"):
        page = open_page(mixed=True)
        switch = page.get_by_role("button", name=f"{name} view")
        if not switch.count():
            check(f"{name}: can be chosen", False)
            page.close()
            continue
        switch.click()
        page.wait_for_timeout(300)
        saved = page.evaluate("fake.calls.filter(c => c.cmd === 'update_settings').map(c => c.args.settings.uiPrefs.libraryView)")
        check(f"{name}: can be chosen and is remembered", saved[-1:] == [name.lower()], saved)
        check(f"{name}: draws only what is near the screen", 5 < page.locator("[role=option]").count() < 120, page.locator("[role=option]").count())
        overlap = page.evaluate("""() => { const r = [...document.querySelectorAll('[role=option]')].map(e => e.getBoundingClientRect());
          let n = 0; for (const a of r) for (const b of r) if (a !== b && a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) n++;
          const w = document.querySelector('[role=listbox]').getBoundingClientRect(); return [n, r.filter(a => a.right > w.right + 1).length]; }""")
        check(f"{name}: tiles never overlap or stick out", overlap == [0, 0], overlap)
        page.locator("[data-id='1']").click()
        seen = [chosen(page)]
        for key in ("ArrowRight", "ArrowDown", "ArrowUp", "ArrowLeft"):
            page.keyboard.press(key)
            page.wait_for_timeout(60)
            seen.append(chosen(page))
        check(f"{name}: arrow keys go to a neighbour and back", None not in seen and len(set(seen)) >= 3 and seen[1] != 1, seen)
        page.keyboard.press("Enter")
        page.wait_for_timeout(200)
        check(f"{name}: Enter pastes the selected clip", page.evaluate("fake.calls.filter(c => c.cmd === 'paste_item').map(c => c.args.id)") == [seen[-1]])
        box = page.get_by_role("listbox", name="Clipboard history")
        for _ in range(30):
            box.evaluate("e => e.scrollTo(0, e.scrollHeight)")
            page.wait_for_timeout(60)
        check(f"{name}: scrolling reaches the oldest clip", page.locator("[data-id='700']").count() == 1)
        page.close()

    # Timeline: the length dragged on the strip is the length that is saved
    page = open_page(mixed=True, settings={"replayEnabled": True, "replaySeconds": 60, "uiPrefs": {"libraryView": "timeline"}})
    strip = page.get_by_role("slider", name="Clip length")
    if strip.count():
        b = strip.bounding_box()
        page.mouse.click(b["x"] + b["width"] * 0.75, b["y"] + b["height"] / 2)
        want = int(strip.get_attribute("aria-valuenow"))
        page.get_by_role("button", name="Save clip").click()
        page.wait_for_timeout(200)
        got = page.evaluate("fake.calls.filter(c => c.cmd === 'save_replay_clip').map(c => c.args.seconds)")
        check("timeline: saves the length chosen on the strip", got == [want] and 13 <= want <= 17, f"{want} {got}")
        strip.focus()
        page.keyboard.press("ArrowLeft")
        check("timeline: the strip works with the keyboard", int(strip.get_attribute("aria-valuenow")) == want + 1)
    else:
        check("timeline: has a replay strip", False)
    page.close()

    # Narrowest window the app allows
    for view in ("split", "wall", "timeline"):
        page = open_page(mixed=True, settings={"uiPrefs": {"libraryView": view, "sidebarCollapsed": False}})
        page.set_viewport_size({"width": 720, "height": 480})
        page.wait_for_timeout(300)
        wide = page.evaluate("[...document.querySelectorAll('main *')].filter(e => e.getBoundingClientRect().right > innerWidth + 1).length")
        check(f"{view}: fits the smallest window", wide == 0, wide)
        page.close()

    # Undo after switching tab
    page = open_page()
    page.get_by_text("clip 1", exact=True).first.click()
    page.keyboard.press("Delete")
    page.wait_for_timeout(200)
    page.get_by_role("button", name="Links").first.click()
    page.wait_for_timeout(400)
    page.get_by_text("Undo", exact=True).first.click()
    page.wait_for_timeout(500)
    check("undo: the Links tab still shows only links",
          page.get_by_text("clip 2", exact=True).count() == 0 and page.get_by_text("example.com").count() > 0)
    page.close()

    # A deleted clip is gone at once, also from the other windows and after quitting
    page = open_page()
    shown = lambda: page.locator("[role=option] >> text=/^clip 3$/").count()
    page.get_by_text("clip 3", exact=True).first.click()
    page.evaluate("fake.setDeleteDelay(250)")
    page.keyboard.press("Delete")
    page.wait_for_timeout(60)
    page.evaluate("fake.emit('library-changed', null)")
    page.wait_for_timeout(120)
    early = shown()
    page.wait_for_timeout(300)
    check("delete: the clip leaves the library right away", page.evaluate("fake.count('plugin') >= 0 && fake.calls.some(c => c.cmd === 'delete_item' && c.args.id === 3)"))
    check("delete: a refresh meanwhile does not show it again", early == 0 and shown() == 0, [early, shown()])
    page.get_by_text("Undo", exact=True).first.click()
    page.wait_for_timeout(500)
    check("undo: the clip is back and selected", shown() > 0 and page.locator("[role=option][aria-selected=true]").first.inner_text().startswith("clip 3"))
    page.evaluate("fake.setDeleteDelay(0); fake.tooLate = true")
    page.keyboard.press("Delete")
    page.wait_for_timeout(200)
    page.get_by_text("Undo", exact=True).first.click()
    page.wait_for_timeout(300)
    check("undo: says so when it is too late", page.get_by_text("too late", exact=False).count() > 0 and shown() == 0)
    page.evaluate("fake.tooLate = false; fake.failDelete = 'database is busy'")
    page.get_by_text("clip 4", exact=True).first.click()
    page.keyboard.press("Delete")
    page.wait_for_timeout(400)
    check("delete: a clip that could not be deleted is shown again",
          page.locator("[role=option] >> text=/^clip 4$/").count() > 0 and page.get_by_text("database is busy").count() > 0)
    page.close()

    # The backend answers on several threads, so a slow answer can come after a newer one
    page = open_page(mixed=True)
    page.evaluate("fake.setSettingsDelays([400, 0])")
    page.get_by_role("button", name="Wall view").click()
    page.wait_for_timeout(60)
    page.get_by_role("button", name="Timeline view").click()
    page.wait_for_timeout(800)
    saved = page.evaluate("fake.saved?.uiPrefs.libraryView")
    check("settings: the last choice is what is saved", saved == "timeline", saved)
    page.close()
    page = open_page()
    page.evaluate("fake.setCountDelays([500, 0])")
    page.evaluate("fake.emit('library-changed', null)")
    page.wait_for_timeout(100)
    page.get_by_text("clip 3", exact=True).first.click()
    page.keyboard.press("Delete")
    page.wait_for_timeout(900)
    side = page.locator("span.font-medium > span.tabular-nums").first.inner_text()
    check("counts: a late answer does not replace a newer one", side == "699", side)
    page.close()

    # Every window has a content policy that stops anything that is not part of SnipClip
    for query in ("", "?mode=snip", "?view=popup", "?view=recorder", "?view=palette", "?view=video-editor", "?view=replay-toast"):
        open_page(query).close()
    page = open_page()
    ordinary = list(blocked)
    blocked.clear()
    page.evaluate("""async () => {
      await fetch("https://example.com/steal").catch(() => {});
      new Image().src = "https://example.com/seen.png";
      const s = document.createElement("script"); s.textContent = "window.injected = true"; document.head.append(s);
      const f = document.createElement("iframe"); f.src = "https://example.com"; document.body.append(f);
    }""")
    page.wait_for_timeout(300)
    stopped = sorted({b.split()[1] for b in blocked})
    check("policy: outside addresses and added scripts are blocked",
          stopped == ["connect-src", "frame-src", "img-src", "script-src-elem"] and not page.evaluate("window.injected"), stopped)
    page.close()
    blocked.clear()

    # A clip that was only translated later must not steal the selection
    page = open_page()
    page.get_by_text("clip 3", exact=True).first.click()
    page.evaluate("""fake.emit("clipboard-item", { id: 2, contentType: "translated", content: "hello world",
      preview: "hello world", isPinned: false, createdAt: new Date().toISOString() })""")
    page.wait_for_timeout(300)
    selected = page.locator('[role=option][aria-selected=true]').first
    check("library: a finished translation keeps the selection",
          selected.count() > 0 and "clip 3" in selected.inner_text(), selected.inner_text().splitlines()[0] if selected.count() else "none")
    page.close()

    # Recording, replay and direct paste only work on Windows
    for system, agent in [("Windows", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)"), ("Linux", "Mozilla/5.0 (X11; Linux x86_64)")]:
        page = open_page(user_agent=agent)
        shown = [page.get_by_title("Record a clip").count() > 0]
        page.get_by_role("button", name="Settings").first.click()
        page.wait_for_timeout(400)
        shown += [page.locator(f"#settings-{s}").count() > 0 for s in ("replay", "recording")]
        shown += [page.get_by_text(t, exact=True).count() > 0 for t in ("Screen recorder", "Direct paste into previous app")]
        check(f"{system}: Windows-only features are {'shown' if system == 'Windows' else 'hidden'}", shown == [system == "Windows"] * 5, shown)
        page.close()

    # Screenshot editor: what was hidden must not come back, in the picture or in the saved file
    page = open_page(mixed=True)
    page.evaluate("""fake.emit("open-screenshot-editor", { vaultId: 2, width: 640, height: 360 })""")
    page.wait_for_selector("[data-snip-editor]")
    page.wait_for_timeout(300)
    scale = min(920 / 640, 540 / 360, 2)
    left, top = (1000 - 640 * scale) / 2, (700 - 360 * scale) / 2 + 10

    def drag(key, x0, y0, x1, y1):
        page.keyboard.press(key)
        page.mouse.move(left + x0 * scale, top + y0 * scale)
        page.mouse.down()
        page.mouse.move(left + x1 * scale, top + y1 * scale, steps=4)
        page.mouse.up()

    drag("r", 40.4, 40.4, 200.6, 100.6)
    drag("b", 100, 20, 300, 120)
    page.wait_for_timeout(100)
    names = page.evaluate("[...document.querySelectorAll('[data-snip-editor] button')].map(b => b.title || b.ariaLabel || '').join('|')")
    check("editor: blur is not presented as safe", "Blur secrets" not in names and "Blackout" in names, names)
    page.get_by_role("button", name="Copy").last.click()
    page.wait_for_timeout(300)
    saved = page.evaluate("""(async () => {
      const call = fake.calls.find((c) => c.cmd === "update_vault_image");
      if (!call) return null;
      const img = new Image(); img.src = call.args.dataUrl; await img.decode();
      const c = document.createElement("canvas"); c.width = img.width; c.height = img.height;
      const x = c.getContext("2d"); x.drawImage(img, 0, 0);
      const at = (px, py) => Math.max(...x.getImageData(px, py, 1, 1).data.slice(0, 3));
      const edgeBlue = () => { const d = x.getImageData(40, 48, 1, 45).data; let t = 0; for (let i = 2; i < d.length; i += 4) t += d[i]; return Math.round(t / 45); };
      return { under: at(150, 70), edge: edgeBlue(), blurred: at(280, 60), hides: call.args.hides };
    })()""")
    check("editor: a blur over a blackout keeps it black", saved and saved["under"] < 90, saved)
    check("editor: a blackout covers its edge pixels fully", saved and saved["edge"] < 62, saved)
    check("editor: hiding something also replaces the saved picture", saved and saved["hides"] is True, saved)
    page.close()

    page = open_page(mixed=True)
    page.evaluate("fake.original = 'changedElsewhere'")
    page.evaluate("""fake.emit("open-screenshot-editor", { vaultId: 2, width: 640, height: 360 })""")
    page.wait_for_selector("[data-snip-editor]")
    page.wait_for_timeout(300)
    drag("r", 40, 40, 200, 100)
    page.get_by_role("button", name="Copy").last.click()
    page.wait_for_timeout(900)
    check("editor: a kept original is reported and the editor stays open",
          page.locator("[data-snip-editor]").get_by_text("It may still show what you hid").count() == 1)
    page.close()

    # Nothing is downloaded before the user says so
    page = open_page()
    page.wait_for_timeout(500)
    check("ffmpeg: nothing is asked or downloaded at start",
          page.get_by_role("dialog").count() == 0 and page.evaluate("fake.count('install_ffmpeg')") == 0)
    page.evaluate("""fake.failFfmpeg = "not the one SnipClip expects"; fake.emit("ffmpeg-needed")""")
    box = page.get_by_role("dialog", name="Recording needs ffmpeg")
    box.wait_for()
    check("ffmpeg: the question says how big and from where", "119 MB" in box.inner_text() and "GitHub" in box.inner_text())
    box.get_by_role("button", name="Download").click()
    page.wait_for_timeout(600)
    check("ffmpeg: shows progress and can be cancelled",
          "60 of 119 MB" in box.inner_text() and box.get_by_role("button", name="Cancel").count() == 1, box.inner_text()[-60:])
    box.get_by_role("button", name="Try again").wait_for()
    check("ffmpeg: a refused file is explained", box.get_by_role("alert").inner_text() == "not the one SnipClip expects")
    page.evaluate("fake.failFfmpeg = null")
    box.get_by_role("button", name="Try again").click()
    page.get_by_role("dialog", name="Ready to record").wait_for()
    page.get_by_role("button", name="Done").click()
    check("ffmpeg: closes when ready", page.get_by_role("dialog").count() == 0)
    page.close()
    page = open_page()
    page.evaluate("""fake.emit("ffmpeg-needed")""")
    page.get_by_role("button", name="Not now").click()
    check("ffmpeg: Not now downloads nothing",
          page.get_by_role("dialog").count() == 0 and page.evaluate("fake.count('install_ffmpeg')") == 0)
    page.close()

    # Wayland takes screenshots outside the app, so a failure has to be told
    page = open_page()
    page.evaluate("""fake.emit("screenshot-failed", { message: "It needs xdg-desktop-portal" })""")
    page.wait_for_timeout(200)
    check("library: a failed screenshot is reported", page.get_by_text("It needs xdg-desktop-portal").count() > 0)
    page.close()

    # These windows are made when needed, so their first message is sent before they listen
    shot = {"vaultId": 7, "width": 640, "height": 360, "thumbnailDataUrl": "data:image/gif;base64,R0lGODlhAQABAAAAACw="}
    page = open_page("?view=popup", missed=shot)
    check("screenshot preview: a new window shows the screenshot", page.locator("img").count() == 1)
    page.close()
    page = open_page("?view=replay-toast", missed={"id": 1, "state": "saving", "title": "Saving clip", "detail": ""})
    check("replay notice: a new window shows the message", page.get_by_text("Saving clip").count() == 1)
    page.evaluate("""fake.emit("replay-toast", { id: 2, state: "saved", title: "Clip saved", detail: "" })""")
    page.wait_for_timeout(100)
    check("replay notice: the next message replaces it", page.get_by_text("Clip saved").count() == 1
          and page.get_by_text("Saving clip").count() == 0)
    page.close()

    # The library is unloaded when hidden: messages wait for it, and open work keeps it
    may_unload = "fake.calls.filter((c) => c.cmd === 'library_has_nothing_open').at(-1)?.args.nothing"
    page = open_page(missed={"event": "ffmpeg-needed", "payload": None})
    check("library: made again, it acts on what it missed", page.get_by_role("dialog").count() == 1)
    check("library: stays loaded while a question is open", page.evaluate(may_unload) is False)
    page.get_by_role("button", name="Not now").click()
    page.wait_for_timeout(100)
    check("library: may be unloaded with nothing open", page.evaluate(may_unload) is True)
    page.evaluate("""fake.emit("open-settings", { section: "replay" })""")
    page.wait_for_timeout(300)
    check("library: stays loaded while settings are open", page.evaluate(may_unload) is False)
    page.close()
    page = open_page(missed={"event": "open-screenshot-editor", "payload": {"vaultId": 2, "width": 640, "height": 360}}, mixed=True)
    page.wait_for_timeout(600)
    check("library: stays loaded while a screenshot is edited", page.evaluate(may_unload) is False)
    page.close()

    # Keyboard: every control can be reached and used without a mouse
    focused = """() => { const e = document.activeElement; return e === document.body ? 'BODY' : e.getAttribute('aria-label') || e.innerText || e.tagName; }"""

    def tab_through(page, presses, key="Tab"):
        seen = []
        for _ in range(presses):
            page.keyboard.press(key)
            seen.append(page.evaluate(focused))
        return seen

    page = open_page("?view=palette")
    seen = tab_through(page, 8)
    check("keyboard, popup: Tab reaches the buttons", {"Clear all", "Emoji", "Close"} <= set(seen), seen)
    check("keyboard, popup: clips are not Tab stops", not any("clip" in s.lower() and s != "Clipboard" for s in seen), seen)
    page.evaluate("document.querySelector('[aria-label=Emoji]').focus()")
    page.keyboard.press("Enter")
    page.wait_for_timeout(200)
    check("keyboard, popup: Enter presses the focused button and pastes nothing",
          page.locator("[aria-label=Emoji][aria-pressed=true]").count() == 1 and page.evaluate("fake.count('paste_item')") == 0)
    page.close()

    page = open_page("?view=palette")
    ring = page.evaluate("""() => { const b = document.querySelector('[aria-label=Close]'); b.focus({ focusVisible: true });
      return getComputedStyle(b).outlineStyle; }""")
    check("keyboard, popup: the focused button is visible", ring == "solid", ring)
    active = """() => { const box = document.querySelector('input[role=combobox]'); if (!box) return null;
      const row = document.getElementById(box.getAttribute('aria-activedescendant'));
      return row && row.getAttribute('role') + ' ' + row.getAttribute('aria-selected') + ' ' + row.innerText.split('\\n')[0]; }"""
    page.locator("input").first.focus()
    page.keyboard.press("ArrowDown")
    check("keyboard, popup: screen readers hear the selected clip", page.evaluate(active) == "option true clip 2", page.evaluate(active))
    page.locator("[data-index='3']").hover()
    page.locator("[data-index='3'] button").click()
    page.wait_for_timeout(200)
    page.keyboard.press("Enter")
    page.wait_for_timeout(300)
    check("popup: Enter still pastes after a button was clicked with the mouse", page.evaluate("fake.count('paste_item')") == 1)
    page.close()

    page = open_page("?view=palette", transforms=[{"kind": "uppercase", "label": "UPPERCASE", "suggested": False}])
    page.wait_for_timeout(300)
    chosen_style = "document.body.innerText.includes('as UPPERCASE')"
    page.keyboard.press("Tab")
    on = page.evaluate(chosen_style)
    page.keyboard.press("Tab")
    check("keyboard, popup: Tab in the search box still changes the paste style", on and not page.evaluate(chosen_style))
    back = tab_through(page, 1, "Shift+Tab")
    check("keyboard, popup: Shift+Tab leaves the search box", back == ["Close"], back)
    page.close()

    page = open_page("?view=palette")
    page.locator("[aria-label=Emoji]").click()
    page.wait_for_timeout(500)
    page.locator("[aria-label='Skin tone']").focus()
    page.keyboard.press("Enter")
    page.wait_for_timeout(200)
    check("keyboard, emoji: Enter on a button does not insert an emoji",
          page.locator("[aria-label='Skin tone'][aria-expanded=true]").count() == 1 and page.evaluate("fake.count('paste_text')") == 0,
          page.evaluate("fake.calls.map(c => c.cmd).slice(-3)"))
    check("keyboard, emoji: the emoji are not 1,900 Tab stops",
          page.evaluate("[...document.querySelectorAll('[data-pick-index]')].filter(b => b.tabIndex >= 0).length") == 0)
    page.close()

    page = open_page(missed={"event": "open-settings", "payload": {"section": "replay"}})
    page.wait_for_timeout(600)
    trigger = page.locator("[aria-haspopup=listbox]").first
    before = trigger.inner_text()
    trigger.focus()
    page.keyboard.press("ArrowDown")
    options = page.locator("[role=listbox] [role=option]")
    count = options.count()
    said = """() => { const e = document.activeElement; const o = document.getElementById(e.getAttribute('aria-activedescendant')); return o && o.innerText; }"""
    first = page.evaluate(said)
    page.keyboard.press("End")
    last = page.evaluate(said)
    check("keyboard, menus: arrows open the menu and move in it", count > 1 and first == before and last not in (None, before), [before, first, last])
    page.keyboard.press("Enter")
    page.wait_for_timeout(100)
    check("keyboard, menus: Enter chooses and closes", trigger.inner_text() == last and options.count() == 0, trigger.inner_text())
    page.keyboard.press("ArrowDown")
    page.keyboard.press("Escape")
    page.wait_for_timeout(100)
    check("keyboard, menus: Escape closes only the menu", options.count() == 0 and trigger.count() == 1 and trigger.is_visible())
    page.keyboard.press("ArrowDown")
    page.keyboard.type(before[0])
    check("keyboard, menus: typing goes to a choice", (page.evaluate(said) or " ")[0].lower() == before[0].lower(), page.evaluate(said))
    page.close()

    inside = """() => { const d = [...document.querySelectorAll('[aria-modal=true]')].at(-1); return !!d && d.contains(document.activeElement); }"""
    for name, options in [("ffmpeg question", {"missed": {"event": "ffmpeg-needed", "payload": None}}), ("lock screen", {"locked": True})]:
        page = open_page(**options)
        start = page.evaluate(inside)
        stays = []
        for _ in range(6):
            page.keyboard.press("Tab")
            stays.append(page.evaluate(inside))
        page.keyboard.press("Shift+Tab")
        stays.append(page.evaluate(inside))
        check(f"keyboard, {name}: Tab stays inside", start and all(stays), [start, *stays])
        if name == "lock screen":
            page.evaluate("document.activeElement.blur()")
            page.keyboard.press("Delete")
            page.keyboard.press("Enter")
            page.wait_for_timeout(200)
            touched = page.evaluate("fake.calls.map(c => c.cmd).filter(c => /delete_item|paste_item|copy_item/.test(c))")
            check("keyboard, lock screen: shortcuts do nothing", touched == [], touched)
        page.close()

    page = open_page(settings={"themeMode": "light", "accentColor": "blue"})
    used = page.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--sc-accent-text')").strip()
    check("light theme: accent text is darker than the accent", used not in ("", "#60a5fa"), used)
    page.close()

    page = open_page(mixed=True)
    page.locator("[data-id='2']").first.dblclick()
    page.wait_for_timeout(500)
    stays = []
    for _ in range(25):
        page.keyboard.press("Tab")
        stays.append(page.evaluate(inside))
    check("keyboard, viewer: Tab stays inside", all(stays), stays.count(True))
    page.close()

    for view in ["Split", "Wall"]:
        page = open_page(mixed=True)
        if view != "Split":
            page.get_by_role("button", name=view).first.click()
            page.wait_for_timeout(300)
        lists = page.locator("[role=listbox][tabindex='0']")
        if lists.count():
            lists.first.focus()
        page.keyboard.press("ArrowDown")
        page.wait_for_timeout(200)
        spoken = page.evaluate("""() => { const o = document.getElementById(document.activeElement.getAttribute('aria-activedescendant'));
          return o && o.getAttribute('role') === 'option' && o.getAttribute('aria-selected') === 'true' ? (o.getAttribute('aria-label') || o.innerText) : null; }""")
        check(f"keyboard, {view}: screen readers hear the selected clip", bool(spoken), spoken)
        page.close()
    page = open_page(mixed=True)
    page.get_by_role("button", name="Wall").first.click()
    page.wait_for_timeout(300)
    names = page.evaluate("[...document.querySelectorAll('[role=option]')].map(o => o.getAttribute('aria-label') || o.innerText)")
    check("keyboard, Wall: a text is announced with its words", any("clip 1" in n for n in names), names[:3])
    page.close()
    # A computer in another language: words stay English like the rest, the clock stays its own
    now = datetime.datetime.now()
    noon = [(now - datetime.timedelta(days=3)).replace(hour=12, minute=5), datetime.datetime(2024, 5, 14, 12, 5)]
    page = open_page(dates=[d.astimezone().isoformat() for d in noon], locale="da-DK")
    days = page.locator("[role=listbox]").first.inner_text()
    english = "Monday Tuesday Wednesday Thursday Friday Saturday Sunday".split()[noon[0].weekday()]
    check("dates: day and month names are English on a Danish computer", english in days and "14 May 2024" in days, days[:120])
    page.get_by_text("clip 2").first.click()
    page.wait_for_timeout(300)
    copied = page.evaluate("[...document.querySelectorAll('dd, div, span')].map(e => e.innerText).find(t => /^14\\D.*2024.*\\d\\d[.:]\\d\\d$/.test(t ?? '') && t.length < 40)")
    check("dates: the preview says it in English with the computer's own clock", copied == "14 May 2024, 12.05", copied)
    page.close()

    ordinary += blocked
    check("policy: nothing SnipClip does itself is blocked", not ordinary, sorted(set(ordinary))[:5])
    browser.close()

print(f"{sum(results)} of {len(results)} passed")
sys.exit(0 if all(results) else 1)
