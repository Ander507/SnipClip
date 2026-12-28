"""Checks of the interface in a headless browser, against a small fake backend.

Usage: npx vite build && python scripts/ui_check.py [dist folder]
Needs: pip install playwright, and Chrome or Edge.
"""
import functools
import http.server
import pathlib
import sys
import threading

from playwright.sync_api import sync_playwright

DIST = sys.argv[1] if len(sys.argv) > 1 else str(pathlib.Path(__file__).parent.parent / "dist")

FAKE = r"""
(() => {
  const callbacks = {}, listeners = {}, calls = [];
  let next = 1, gifFails = false, searchDelay = 0;
  const item = (id, type, text, pinned = false) => ({
    id, contentType: type, content: text, preview: text.slice(0, 120), isPinned: pinned,
    createdAt: new Date(Date.now() - id * 60000).toISOString(),
    sourceApp: null, width: null, height: null, contentLength: text.length, contentTruncated: false });
  let items = Array.from({ length: 700 }, (_, i) =>
    i % 10 === 5 ? item(i + 1, "link", `https://example.com/${i + 1}`) : item(i + 1, "text", `clip ${i + 1}`));
  const inTab = (i, c) => !c || c === "all" || (c === "links" ? i.contentType === "link" : c === "text" ? i.contentType === "text" : false);
  const find = (q) => items.filter((i) => !q || i.content.includes(q));
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const commands = {
    list_items: ({ category, query, limit }) => find(query).filter((i) => inTab(i, category)).slice(0, limit),
    search_clipboard: async ({ query, limit }) => { const found = find(query).slice(0, limit ?? 25); await sleep(searchDelay); return found; },
    category_counts: () => [["all", items.length], ["links", 70], ["text", 630]],
    delete_item: ({ id }) => { items = items.filter((i) => i.id !== id); },
    get_settings: () => ({ directPasteEnabled: true, klipyApiKey: "x" }),
    vault_status: () => ({ locked: false, enabled: false }),
    paste_target_info: () => ({ name: "Notepad", title: "Untitled" }),
    paste_item: () => ({ pasted: true, fallbackCopy: false }),
    transform_options: () => [],
    get_clipboard_paused: () => false,
    klipy_gifs: async ({ page }) => { await sleep(60); return gifs(page); },
  };
  const gifs = (page) => {
    if (gifFails && page > 1) throw "offline";
    return { hasNext: true, items: Array.from({ length: 6 }, (_, i) => ({ id: `${page}-${i}`, slug: `g${page}${i}`,
      title: `gif ${page}-${i}`, previewUrl: "data:,", gifUrl: "data:,", width: 200, height: 40 })) };
  };
  window.fake = {
    calls, setSearchDelay: (ms) => (searchDelay = ms), failGifs: (on) => (gifFails = on),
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


class Quiet(http.server.SimpleHTTPRequestHandler):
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

    def open_page(query="", **options):
        page = browser.new_page(viewport={"width": 1000, "height": 700}, **options)
        page.on("pageerror", lambda e: print("      page error:", str(e)[:200]))
        page.add_init_script(FAKE)
        page.goto(URL + query)
        page.wait_for_timeout(700)
        page.set_default_timeout(3000)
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
    before = page.evaluate("fake.count('list_items')")
    page.wait_for_timeout(600)
    check("library: loading stops at the end", page.evaluate("fake.count('list_items')") == before, before)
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

    # Wayland takes screenshots outside the app, so a failure has to be told
    page = open_page()
    page.evaluate("""fake.emit("screenshot-failed", { message: "It needs xdg-desktop-portal" })""")
    page.wait_for_timeout(200)
    check("library: a failed screenshot is reported", page.get_by_text("It needs xdg-desktop-portal").count() > 0)
    page.close()
    browser.close()

print(f"{sum(results)} of {len(results)} passed")
sys.exit(0 if all(results) else 1)
