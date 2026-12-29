import { Fragment, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import clsx from "clsx";
import { ClipboardList, GripHorizontal, ImagePlay, Omega, Search, Smile, Wand2, X } from "lucide-react";
import {
  clearHistory,
  copyText,
  formatHotkeyLabel,
  pasteFile,
  pasteText,
  prepareGif,
  type GifItem,
  hideCommandPalette,
  pasteItem,
  pasteItems,
  pasteTargetInfo,
  NO_PASTE_TARGET_MESSAGE,
  searchClipboard,
  togglePin,
  transformOptions,
  transformPreview,
  type PaletteShowPayload,
  type PasteMode,
  type PasteResult,
  type PasteTarget,
  type TransformKind,
  type TransformOption,
  openInLibrary,
} from "./lib/api";
import type { ClipboardItem } from "./lib/types";
import { useThemeSync } from "./lib/themeSync";
import { DEFAULT_UI_PREFS, normalizeUiPrefs, type PaletteAnchor, type UiPrefs } from "./lib/uiPrefs";
import { useNow } from "./lib/itemMeta";
import { PaletteItem } from "./components/palette/PaletteItem";
import { useCursorPlacement, type Point } from "./components/palette/useCursorPlacement";
import { useDragPosition } from "./components/palette/useDragPosition";
import { EmojiPanel, type PanelKeyHandler } from "./components/palette/EmojiPanel";
import { TextPickerPanel } from "./components/palette/TextPickerPanel";
import { GifPanel, type GifInsertMode } from "./components/palette/GifPanel";
import { KAOMOJI_GROUPS } from "./lib/picker/kaomoji";
import { SYMBOL_GROUPS } from "./lib/picker/symbols";

const CLEAR_CONFIRM_MS = 3000;

type PaletteTab = "clipboard" | "emoji" | "gif" | "kaomoji" | "symbols";

const TABS: { id: PaletteTab; label: string; placeholder: string; icon: ReactNode }[] = [
  { id: "clipboard", label: "Clipboard", placeholder: "Search clipboard", icon: <ClipboardList size={15} /> },
  { id: "emoji", label: "Emoji", placeholder: "Search emoji", icon: <Smile size={15} /> },
  { id: "gif", label: "GIFs", placeholder: "Search KLIPY GIFs", icon: <ImagePlay size={15} /> },
  {
    id: "kaomoji",
    label: "Kaomoji",
    placeholder: "Search kaomoji",
    icon: <span className="text-[11px] font-semibold leading-none">;-)</span>,
  },
  { id: "symbols", label: "Symbols", placeholder: "Search symbols", icon: <Omega size={15} /> },
];

/** Backdrop flex alignment per anchor; "cursor" positions the panel absolutely instead. */
const ANCHOR_LAYOUT: Record<Exclude<PaletteAnchor, "cursor">, string> = {
  "bottom-right": "items-end justify-end p-5 pb-8 pr-6",
  "bottom-center": "items-end justify-center p-5 pb-8",
  center: "items-center justify-center p-5",
};

function isTextual(item: ClipboardItem | undefined): boolean {
  if (!item) return false;
  return !["image", "screenshot", "video", "gif"].includes(item.contentType);
}

function SectionLabel({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <p
      className={clsx(
        "px-2 pb-0.5 text-[12px] font-semibold text-fg-muted",
        className
      )}
    >
      {children}
    </p>
  );
}

/** Floating Win+V-style clipboard history. */
export function CommandPalette() {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<ClipboardItem[]>([]);
  const [selected, setSelected] = useState(0);
  const [loading, setLoading] = useState(false);
  const [hotkeys, setHotkeys] = useState("Alt+C · Ctrl+Shift+D");
  const [directPaste, setDirectPaste] = useState(false);
  const [prefs, setPrefs] = useState<UiPrefs>(DEFAULT_UI_PREFS);
  const [cursor, setCursor] = useState<Point | null>(null);
  const [shownAt, setShownAt] = useState(() => Date.now());
  const [picked, setPicked] = useState<number[]>([]);
  const [options, setOptions] = useState<TransformOption[]>([]);
  const [transform, setTransform] = useState<TransformKind | null>(null);
  const [preview, setPreview] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Non-error status line, e.g. "Copied — no app to paste into"
  const [notice, setNotice] = useState<string | null>(null);
  // The app Enter pastes into; null = nothing safe is tracked, so Enter only copies
  const [pasteTarget, setPasteTarget] = useState<PasteTarget | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [tab, setTab] = useState<PaletteTab>("clipboard");
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const ignoreBlurRef = useRef(false);
  const searchSeqRef = useRef(0);
  const queryRef = useRef(query);
  queryRef.current = query;
  // The search the shown results answer (null = none yet) and the one being fetched. Enter must
  // never paste a result of an older search.
  const resultsForRef = useRef<string | null>(null);
  const searchingRef = useRef<{ query: string; done: Promise<ClipboardItem[] | null> } | null>(null);
  const confirmTimerRef = useRef<number | undefined>(undefined);
  // Emoji / GIF / kaomoji / symbol panels handle their own arrow keys and Enter
  const panelKeyRef = useRef<PanelKeyHandler | null>(null);
  // Read through a ref so runSearch stays stable for the mount-time listeners.
  const maxItemsRef = useRef(prefs.paletteMaxItems);
  maxItemsRef.current = prefs.paletteMaxItems;

  // Theme, dock hotkey, direct-paste and popup prefs follow every Settings save via `settings-changed`.
  useThemeSync({
    effects: false,
    onSettings: (s) => {
      setHotkeys(
        [s.hotkeyPalette || "Alt+C", s.hotkeyDock || "Control+Shift+D"]
          .map(formatHotkeyLabel)
          .join(" · ")
      );
      setDirectPaste(s.directPasteEnabled ?? false);
      setPrefs(normalizeUiPrefs(s.uiPrefs));
    },
  });

  // Timers are throttled while the window is hidden, so don't trust `useNow` right after a show.
  const now = Math.max(useNow(), shownAt);
  const current = results[selected];
  const atCursor = prefs.paletteAnchor === "cursor" && cursor !== null;
  const drag = useDragPosition(panelRef, prefs.paletteAnchor, shownAt);
  const placement = useCursorPlacement(panelRef, atCursor && !drag.pos ? cursor : null);

  /** Resolves to the results, or null when a newer search replaced this one or it failed. */
  const runSearch = useCallback((q: string): Promise<ClipboardItem[] | null> => {
    const seq = ++searchSeqRef.current;
    const search = async () => {
      setLoading(true);
      try {
        const items = await searchClipboard(q, maxItemsRef.current);
        if (seq !== searchSeqRef.current) return null;
        resultsForRef.current = q;
        setResults(items);
        setSelected(0);
        return items;
      } catch (err) {
        console.error(err);
        if (seq === searchSeqRef.current) {
          resultsForRef.current = q;
          setResults([]);
        }
        return null;
      } finally {
        if (seq === searchSeqRef.current) {
          searchingRef.current = null;
          setLoading(false);
        }
      }
    };
    const done = search();
    if (seq === searchSeqRef.current) searchingRef.current = { query: q, done };
    return done;
  }, []);

  const refreshPasteTarget = useCallback(async () => {
    try {
      setPasteTarget(await pasteTargetInfo());
    } catch {
      setPasteTarget(null);
    }
  }, []);

  const dismiss = useCallback(async () => {
    try {
      await hideCommandPalette();
    } catch {
      await getCurrentWindow().hide();
    }
  }, []);

  const disarmClear = useCallback(() => {
    window.clearTimeout(confirmTimerRef.current);
    setConfirmClear(false);
  }, []);

  useEffect(() => {
    document.documentElement.classList.add("palette-mode");
    document.body.classList.add("palette-mode");
    const root = document.getElementById("root");
    document.documentElement.style.backgroundColor = "transparent";
    document.body.style.backgroundColor = "transparent";
    if (root) root.style.backgroundColor = "transparent";

    void runSearch("");
    void refreshPasteTarget();

    let cancelled = false;
    let unlistenShow: (() => void) | undefined;
    let unlistenBlur: (() => void) | undefined;

    void listen<PaletteShowPayload>("palette-show", ({ payload }) => {
      ignoreBlurRef.current = true;
      window.setTimeout(() => {
        ignoreBlurRef.current = false;
      }, 250);
      const x = payload?.cursorX;
      const y = payload?.cursorY;
      setCursor(
        typeof x === "number" && typeof y === "number" && Number.isFinite(x) && Number.isFinite(y)
          ? { x, y }
          : null
      );
      setShownAt(Date.now());
      setTab("clipboard");
      setQuery("");
      setSelected(0);
      setPicked([]);
      setTransform(null);
      setError(null);
      setNotice(null);
      disarmClear();
      resultsForRef.current = null; // what it showed last time may be out of date
      void runSearch("");
      // capture_target_now ran before this event, so the tracked app is the one you came from
      void refreshPasteTarget();
      requestAnimationFrame(() => inputRef.current?.focus());
    }).then((u) => {
      if (cancelled) u();
      else unlistenShow = u;
    });

    void getCurrentWindow()
      .onFocusChanged(({ payload: focused }) => {
        if (!focused && !ignoreBlurRef.current) void dismiss();
      })
      .then((u) => {
        if (cancelled) u();
        else unlistenBlur = u;
      });

    requestAnimationFrame(() => inputRef.current?.focus());

    return () => {
      cancelled = true;
      unlistenShow?.();
      unlistenBlur?.();
      window.clearTimeout(confirmTimerRef.current);
      document.documentElement.classList.remove("palette-mode");
      document.body.classList.remove("palette-mode");
    };
  }, [runSearch, dismiss, disarmClear, refreshPasteTarget]);

  useEffect(() => {
    if (tab !== "clipboard") return;
    const t = window.setTimeout(() => {
      // Enter may have started this search already
      if (searchingRef.current?.query !== query && resultsForRef.current !== query) {
        void runSearch(query);
      }
    }, 100);
    return () => window.clearTimeout(t);
  }, [query, runSearch, tab]);

  useEffect(() => {
    void runSearch(queryRef.current);
  }, [prefs.paletteMaxItems, runSearch]);

  function switchTab(next: PaletteTab) {
    if (next === tab) return;
    setTab(next);
    setQuery("");
    setError(null);
    panelKeyRef.current = null;
    requestAnimationFrame(() => inputRef.current?.focus());
  }

  /** A paste that found no safe app only copied: say so and keep the popup open. */
  function noteFallback(result: PasteResult) {
    if (!result.fallbackCopy) return;
    setNotice(NO_PASTE_TARGET_MESSAGE);
    void refreshPasteTarget();
  }

  async function insertText(text: string, mode: PasteMode) {
    try {
      setError(null);
      setNotice(null);
      // Opt-in: without Direct paste, only copy and close
      noteFallback(await pasteText(text, directPaste ? mode : "copyOnly"));
    } catch (err) {
      setError(String(err));
    }
  }

  async function insertGif(gif: GifItem, mode: GifInsertMode) {
    if (mode === "link") {
      await copyText(gif.gifUrl);
      await dismiss();
      return;
    }
    setNotice(null);
    const path = await prepareGif(gif.gifUrl, gif.slug);
    noteFallback(await pasteFile(path, directPaste ? mode : "copyOnly"));
  }

  function openPopupSettings() {
    void openInLibrary("open-settings", { section: "popup" }).catch(console.error);
    void dismiss();
  }

  useEffect(() => {
    // Item 0 sits under the "Pinned" heading — scroll fully up so the heading shows too.
    if (selected === 0) {
      listRef.current?.scrollTo({ top: 0 });
      return;
    }
    const el = listRef.current?.querySelector(`[data-index="${selected}"]`);
    el?.scrollIntoView({ block: "nearest" });
  }, [selected, results]);

  // Content-aware transform bar follows the highlighted clip
  useEffect(() => {
    setTransform(null);
    setPreview(null);
    if (!isTextual(current)) {
      setOptions([]);
      return;
    }
    let live = true;
    void transformOptions(current.id)
      .then((opts) => {
        if (live) setOptions(opts);
      })
      .catch(() => {
        if (live) setOptions([]);
      });
    return () => {
      live = false;
    };
  }, [current?.id]);

  useEffect(() => {
    if (!transform || !current) {
      setPreview(null);
      return;
    }
    let live = true;
    void transformPreview(current.id, transform)
      .then((text) => {
        if (live) {
          setPreview(text);
          setError(null);
        }
      })
      .catch((err) => {
        if (live) {
          setPreview(null);
          setError(String(err));
        }
      });
    return () => {
      live = false;
    };
  }, [transform, current?.id]);

  function togglePick(id: number) {
    setPicked((prev) =>
      prev.includes(id) ? prev.filter((p) => p !== id) : [...prev, id]
    );
  }

  function cycleTransform(direction: 1 | -1) {
    if (options.length === 0) return;
    const chain: (TransformKind | null)[] = [null, ...options.map((o) => o.kind)];
    const at = chain.indexOf(transform);
    const next = chain[(at + direction + chain.length) % chain.length];
    setTransform(next ?? null);
  }

  /** Enter: act on what the typed search finds, waiting for it when it is still running. */
  async function activateSelected(mode: PasteMode, fieldFill = false) {
    if (picked.length > 0 || resultsForRef.current === query) {
      await activate(results[selected], mode, fieldFill);
      return;
    }
    const running = searchingRef.current;
    const found = await (running?.query === query ? running.done : runSearch(query));
    if (found?.[0] && queryRef.current === query) await activate(found[0], mode, fieldFill);
  }

  async function activate(
    item: ClipboardItem | undefined,
    mode: PasteMode = "paste",
    fieldFill = false
  ) {
    if (!item && picked.length === 0) return;
    // Opt-in: without Direct paste, only stage the clipboard and close
    const effective: PasteMode = directPaste ? mode : "copyOnly";
    try {
      setError(null);
      setNotice(null);
      if (picked.length > 1) {
        noteFallback(
          await pasteItems(
            picked,
            effective,
            transform,
            directPaste && fieldFill ? "tab" : "none"
          )
        );
      } else if (item) {
        const id = picked[0] ?? item.id;
        noteFallback(await pasteItem(id, effective, transform));
      }
    } catch (err) {
      setError(String(err));
    }
  }

  async function handlePin(id: number, e: React.MouseEvent) {
    e.stopPropagation();
    e.preventDefault();
    try {
      await togglePin(id);
      void emit("library-changed");
      await runSearch(query);
    } catch (err) {
      console.error(err);
    }
  }

  // Two-step: the first click arms the button, a second click within CLEAR_CONFIRM_MS clears.
  async function handleClearAll() {
    if (!confirmClear) {
      window.clearTimeout(confirmTimerRef.current);
      setConfirmClear(true);
      confirmTimerRef.current = window.setTimeout(() => setConfirmClear(false), CLEAR_CONFIRM_MS);
      return;
    }
    disarmClear();
    try {
      await clearHistory();
      void emit("library-changed");
      setPicked([]);
      await runSearch(query);
    } catch (err) {
      console.error(err);
    }
  }

  function onKeyDown(e: React.KeyboardEvent) {
    // Ctrl+F: focus + select the search text (also stops the webview's find bar)
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f") {
      e.preventDefault();
      inputRef.current?.focus();
      inputRef.current?.select();
      return;
    }
    if (e.ctrlKey && e.key === "Tab") {
      e.preventDefault();
      const at = TABS.findIndex((t) => t.id === tab);
      switchTab(TABS[(at + (e.shiftKey ? -1 : 1) + TABS.length) % TABS.length].id);
      return;
    }
    // A focused button owns these keys. Clicks never focus one, see the panel's onMouseDown.
    const onButton = e.target instanceof HTMLButtonElement;
    if (onButton && ["Enter", " ", "Tab"].includes(e.key) && !e.ctrlKey) return;
    if (tab !== "clipboard") {
      if (e.key === "Escape") {
        e.preventDefault();
        void dismiss();
        return;
      }
      if (panelKeyRef.current?.(e)) e.preventDefault();
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      if (transform) {
        setTransform(null);
        return;
      }
      if (picked.length > 0) {
        setPicked([]);
        return;
      }
      void dismiss();
      return;
    }
    // Ctrl or Alt with 1..9 fires the Nth clip straight into the app you came from
    if (e.altKey !== e.ctrlKey && !e.metaKey && !e.shiftKey && /^Digit[1-9]$/.test(e.code)) {
      const index = Number(e.code.slice(5)) - 1;
      if (results[index]) {
        e.preventDefault();
        void activate(results[index]);
      }
      return;
    }
    if (e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey && e.code === "Space") {
      e.preventDefault();
      if (current) togglePick(current.id);
      return;
    }
    if (e.key === "Tab") {
      // Without a paste style to change it moves on, like anywhere else
      if (options.length === 0 || (e.shiftKey && !transform)) return;
      e.preventDefault();
      cycleTransform(e.shiftKey ? -1 : 1);
      return;
    }
    // Plain Up/Down only: Shift/Ctrl+arrows stay native text editing in the search box
    const plainArrow = !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey;
    if (e.key === "ArrowDown" && plainArrow) {
      e.preventDefault();
      setSelected((i) => Math.min(i + 1, Math.max(0, results.length - 1)));
      return;
    }
    if (e.key === "ArrowUp" && plainArrow) {
      e.preventDefault();
      setSelected((i) => Math.max(i - 1, 0));
      return;
    }
    if (e.key === "p" || e.key === "P") {
      // Plain P pins when the search box is not focused (same as the main window); Ctrl+P pins
      // from anywhere, including while typing a query.
      const plain = !e.ctrlKey && !e.metaKey && !e.altKey;
      const ctrlOnly = e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey;
      if (ctrlOnly) e.preventDefault(); // never open the webview print dialog
      const item = results[selected];
      if (item && ((plain && document.activeElement !== inputRef.current) || ctrlOnly)) {
        e.preventDefault();
        void togglePin(item.id)
          .then(() => {
            void emit("library-changed");
            return runSearch(query);
          })
          .catch(console.error);
        return;
      }
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (e.ctrlKey || e.metaKey) {
        void activateSelected("copyOnly");
      } else if (e.shiftKey) {
        // keystroke mode: type it out, or walk form fields when several are picked
        void activateSelected(picked.length > 1 ? "paste" : "typeOut", picked.length > 1);
      } else {
        void activateSelected("paste");
      }
    }
  }

  const activeTransformLabel = options.find((o) => o.kind === transform)?.label;
  // Same wording as the main window: Enter pastes only when a verified app is tracked
  const enterAction = directPaste && pasteTarget ? `paste into ${pasteTarget.name}` : "copy";
  const footerTitle =
    "Enter paste · Ctrl+Enter copy · Ctrl+1–9 paste that clip · Ctrl+F search · Ctrl+P pin · Tab transform · Ctrl+Space pick · Esc close";
  const footerHint = !directPaste
    ? "Enter copy · Ctrl+P pin · enable Direct paste in Settings"
    : tab === "gif"
      ? `Enter ${enterAction.replace("paste", "paste GIF")} · Shift+Enter copy link · Ctrl+Enter copy`
      : tab !== "clipboard"
        ? `Enter ${enterAction} · Shift+Enter type · Ctrl+Enter copy`
        : picked.length > 1
          ? "Enter merge · Shift+Enter fill fields (Tab) · Ctrl+Enter copy"
          : activeTransformLabel
            ? `Enter ${enterAction} as ${activeTransformLabel} · Tab next`
            : [
                `Enter ${enterAction}`,
                "Ctrl+Enter copy",
                "Ctrl+P pin",
                options.length > 0 ? "Tab transform" : null,
              ]
                .filter(Boolean)
                .join(" · ");
  // Search puts pins first; split them out only for the plain recent list.
  const showSections = !query.trim() && results[0]?.isPinned === true;
  const firstRecent = showSections ? results.findIndex((r) => !r.isPinned) : -1;

  return (
    <div
      className={clsx(
        "flex h-full min-h-0 w-full bg-transparent",
        atCursor || drag.pos
          ? "relative"
          : ANCHOR_LAYOUT[prefs.paletteAnchor === "cursor" ? "bottom-right" : prefs.paletteAnchor]
      )}
      onMouseDown={() => void dismiss()}
      onKeyDown={onKeyDown}
    >
      <div
        ref={panelRef}
        className={clsx(
          "command-palette-shell flex h-[min(80vh,600px)] max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-2xl border border-line-strong bg-raised/95 shadow-2xl backdrop-blur-xl",
          (atCursor || drag.pos) && "absolute"
        )}
        style={{
          width: prefs.paletteWidth,
          ...(drag.pos
            ? drag.pos
            : atCursor && cursor
              ? {
                  left: placement?.left ?? cursor.x + 8,
                  top: placement?.top ?? cursor.y + 8,
                }
              : null),
        }}
        onMouseDown={(e) => {
          e.stopPropagation();
          // Keep the focus in the search box, so that Enter still pastes after a click
          if ((e.target as HTMLElement).closest("button, [role=option]")) e.preventDefault();
        }}
      >
        {/* Drag handle + tabs — like the Win+V header */}
        <div
          className={clsx(
            "flex shrink-0 select-none items-center gap-0.5 border-b border-line px-1.5 pt-1.5",
            drag.dragging ? "cursor-grabbing" : "cursor-grab"
          )}
          onPointerDown={drag.onPointerDown}
          onDoubleClick={drag.reset}
          title="Drag to move · double-click to snap back"
        >
          <GripHorizontal size={14} className="mx-1 mb-1.5 shrink-0 text-fg-faint" />
          {TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              onClick={() => switchTab(t.id)}
              title={`${t.label} (Ctrl+Tab)`}
              aria-label={t.label}
              aria-pressed={tab === t.id}
              className={clsx(
                "relative mb-1 flex h-8 w-9 items-center justify-center rounded-md transition",
                tab === t.id ? "bg-hover text-fg" : "text-fg-muted hover:bg-hover hover:text-fg"
              )}
            >
              {t.icon}
              {tab === t.id && (
                <span className="absolute -bottom-1 left-1/2 h-0.5 w-4 -translate-x-1/2 rounded-full bg-accent" />
              )}
            </button>
          ))}
          <div className="flex-1" />
          <button
            type="button"
            onClick={() => void dismiss()}
            className="mb-1 rounded-md p-1.5 text-fg-muted transition hover:bg-hover hover:text-fg"
            title="Close"
            aria-label="Close"
          >
            <X size={14} />
          </button>
        </div>

        {/* Search */}
        <div className="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2">
          <Search size={15} className="shrink-0 text-fg-muted" />
          <input
            ref={inputRef}
            type="text"
            {...(tab === "clipboard" && {
              role: "combobox",
              "aria-autocomplete": "list" as const,
              "aria-expanded": results.length > 0,
              "aria-controls": "popup-clips",
              "aria-activedescendant": results[selected] && `popup-clip-${results[selected].id}`,
            })}
            aria-label={TABS.find((t) => t.id === tab)?.placeholder}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={TABS.find((t) => t.id === tab)?.placeholder}
            spellCheck={false}
            autoComplete="off"
            className="min-w-0 flex-1 bg-transparent text-[13px] text-fg outline-none placeholder:text-fg-faint"
          />
          {query && (
            <button
              type="button"
              onClick={() => {
                setQuery("");
                inputRef.current?.focus();
              }}
              className="rounded-md p-1 text-fg-faint transition hover:bg-hover hover:text-fg"
              aria-label="Clear search"
            >
              <X size={12} />
            </button>
          )}
        </div>

        {tab === "emoji" && (
          <EmojiPanel query={query} keyRef={panelKeyRef} onInsert={(t, m) => void insertText(t, m)} />
        )}
        {tab === "gif" && (
          <GifPanel
            query={query}
            setQuery={setQuery}
            keyRef={panelKeyRef}
            onInsert={insertGif}
            onOpenSettings={openPopupSettings}
          />
        )}
        {tab === "kaomoji" && (
          <TextPickerPanel
            kind="kaomoji"
            groups={KAOMOJI_GROUPS}
            query={query}
            keyRef={panelKeyRef}
            onInsert={(t, m) => void insertText(t, m)}
          />
        )}
        {tab === "symbols" && (
          <TextPickerPanel
            kind="symbols"
            groups={SYMBOL_GROUPS}
            query={query}
            keyRef={panelKeyRef}
            onInsert={(t, m) => void insertText(t, m)}
          />
        )}

        {tab === "clipboard" && (
        <>
        {/* Clipboard section */}
        <div className="flex shrink-0 items-center justify-between px-4 pb-1 pt-3">
          <h2 className="text-[12px] font-semibold tracking-wide text-fg-secondary">
            {picked.length > 0 ? `${picked.length} picked` : "Clipboard"}
          </h2>
          {picked.length > 0 ? (
            <button
              type="button"
              onClick={() => setPicked([])}
              className="rounded-md px-2 py-0.5 text-[11px] text-fg-muted transition hover:bg-hover hover:text-fg"
            >
              Clear picks
            </button>
          ) : (
            <button
              type="button"
              onClick={() => void handleClearAll()}
              title={confirmClear ? "Click again to delete every unpinned clip" : undefined}
              className={clsx(
                "rounded-md px-2 py-0.5 text-[11px] transition",
                confirmClear
                  ? "bg-danger/10 font-medium text-danger"
                  : "text-fg-muted hover:bg-hover hover:text-fg"
              )}
            >
              {confirmClear ? "Clear all?" : "Clear all"}
            </button>
          )}
        </div>

        <div
          ref={listRef}
          id="popup-clips"
          tabIndex={-1} // browsers make scrolling boxes a Tab stop
          role={results.length > 0 ? "listbox" : undefined}
          aria-label="Clipboard history"
          className="min-h-0 flex-1 space-y-0.5 overflow-y-auto px-2 pb-2 pt-1">
          {loading && results.length === 0 ? (
            <p className="px-1 py-4 text-center text-[12px] text-fg-muted">Loading…</p>
          ) : results.length === 0 ? (
            <p className="px-1 py-6 text-center text-[12px] text-fg-muted">
              {query.trim()
                ? "No matches"
                : "Copy something — recent clips show up here"}
            </p>
          ) : (
            results.map((item, index) => (
              <Fragment key={item.id}>
                {showSections && index === 0 && <SectionLabel>Pinned</SectionLabel>}
                {index === firstRecent && <SectionLabel className="pt-1">Recent</SectionLabel>}
                <PaletteItem
                  item={item}
                  index={index}
                  selected={index === selected}
                  pickOrder={picked.indexOf(item.id)}
                  showImages={prefs.paletteShowImages}
                  now={now}
                  onHover={() => setSelected(index)}
                  onClick={(e) => {
                    if (e.ctrlKey || e.metaKey) {
                      togglePick(item.id);
                      return;
                    }
                    void activate(results[index]);
                  }}
                  onTogglePin={(e) => void handlePin(item.id, e)}
                />
              </Fragment>
            ))
          )}
        </div>

        {/* Transform bar — content-aware hits first, Tab cycles */}
        {options.length > 0 && (
          <div className="shrink-0 border-t border-line px-2 py-1.5">
            <div className="flex gap-1 overflow-x-auto pb-0.5">
              <Wand2 size={12} className="mt-1 shrink-0 text-fg-faint" />
              {options.map((opt) => (
                <button
                  key={opt.kind}
                  type="button"
                  onClick={() =>
                    setTransform((prev) => (prev === opt.kind ? null : opt.kind))
                  }
                  className={clsx(
                    "shrink-0 whitespace-nowrap rounded-md px-1.5 py-0.5 text-[10.5px] transition",
                    transform === opt.kind
                      ? "bg-accent text-accent-fg"
                      : opt.suggested
                        ? "bg-hover text-fg-secondary hover:bg-line-strong"
                        : "text-fg-muted hover:bg-hover hover:text-fg"
                  )}
                >
                  {opt.label}
                </button>
              ))}
            </div>
            {preview && (
              <p className="mt-1 max-h-10 overflow-hidden whitespace-pre-wrap break-words px-1 font-mono text-[11px] leading-snug text-accent-text/90">
                {preview.slice(0, 220)}
              </p>
            )}
          </div>
        )}

        </>
        )}

        {error && (
          <p className="shrink-0 border-t border-danger/30 bg-danger/10 px-3 py-1.5 text-[10.5px] text-danger">
            {error}
          </p>
        )}
        {notice && !error && (
          <p
            role="status"
            className="shrink-0 border-t border-line bg-hover px-3 py-1.5 text-[10.5px] text-fg-secondary"
          >
            {notice}
          </p>
        )}

        <div className="flex shrink-0 items-center justify-between gap-2 border-t border-line px-3 py-2 text-[11px] text-fg-faint">
          <span className="truncate" title={footerTitle}>
            {footerHint}
          </span>
          <span className="shrink-0 font-mono text-fg-muted">
            {hotkeys}
          </span>
        </div>
      </div>
    </div>
  );
}
