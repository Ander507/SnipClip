import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { neighbour, type Direction, type Layout, type Placed } from "../../lib/viewLayout";

interface Props {
  layout: (width: number) => Layout;
  selectedId: number | null;
  onSelect: (id: number) => void;
  onEndReached: () => void;
  /** False for a single column, where Left and Right have nothing to do. */
  sideways?: boolean;
  className?: string;
  renderTile: (tile: Placed) => ReactNode;
  renderLabel?: (title: string, detail?: string) => ReactNode;
}

const OVERSCAN = 400;
const STEP = 150;
const KEYS: Record<string, Direction> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
};

/** True when the key belongs to whatever has the focus, not to the clips. */
function keyIsTaken(target: HTMLElement | null, sideways: boolean): boolean {
  if (document.querySelector("[data-media-viewer],[data-snip-editor]")) return true;
  if (!target) return false;
  if (target.closest("textarea,select,[role=slider]") || target.isContentEditable) return true;
  if (target.tagName !== "INPUT") return false;
  const input = target as HTMLInputElement;
  // The search box keeps Up and Down for the clips; Left and Right move its caret once it has text
  return !input.placeholder.startsWith("Search clips") || (sideways && input.value !== "");
}

/** Scrolling area shared by the three views: places tiles, draws the visible ones, moves with arrows. */
export function TileCanvas({
  layout,
  selectedId,
  onSelect,
  onEndReached,
  sideways = true,
  className,
  renderTile,
  renderLabel,
}: Props) {
  const boxRef = useRef<HTMLDivElement>(null);
  const sizerRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });
  const [top, setTop] = useState(0);

  useLayoutEffect(() => {
    const box = boxRef.current;
    const sizer = sizerRef.current;
    if (!box || !sizer) return;
    const update = () => setSize({ w: sizer.clientWidth, h: box.clientHeight });
    update();
    const observer = new ResizeObserver(update);
    observer.observe(box);
    observer.observe(sizer);
    return () => observer.disconnect();
  }, []);

  const placed = useMemo(() => layout(size.w), [layout, size.w]);
  const from = top - OVERSCAN;
  const to = top + size.h + STEP + OVERSCAN;
  const shown = useMemo(
    () => ({
      tiles: placed.tiles.filter((t) => t.y + t.h > from && t.y < to),
      labels: placed.labels.filter((l) => l.y + 30 > from && l.y < to),
    }),
    [placed, from, to]
  );

  // Ask for older clips a little before the end comes into view
  const nearEnd = size.h > 0 && placed.height - to < 800;
  useEffect(() => {
    if (nearEnd && placed.tiles.length > 0) onEndReached();
  }, [nearEnd, placed.tiles.length, onEndReached]);

  // Follow the selection when it changes or its clip moves, but never fight a manual scroll
  const lastSeen = useRef<string>("");
  useLayoutEffect(() => {
    const box = boxRef.current;
    const tile = placed.tiles.find((t) => t.item.id === selectedId);
    if (!box || !tile || size.h === 0) return;
    const place = `${selectedId}:${tile.y}`;
    if (lastSeen.current === place) return;
    lastSeen.current = place;
    // The first row under a heading brings its heading along
    const label = placed.labels.some((l) => l.y < tile.y && tile.y - l.y <= 30);
    const start = tile.y - (label ? 34 : 8);
    if (start < box.scrollTop) box.scrollTop = start;
    else if (tile.y + tile.h + 8 > box.scrollTop + size.h) box.scrollTop = tile.y + tile.h + 8 - size.h;
  }, [placed, selectedId, size.h]);

  const nav = useRef({ tiles: placed.tiles, selectedId, onSelect });
  nav.current = { tiles: placed.tiles, selectedId, onSelect };
  useEffect(() => {
    // Capture phase: runs before the window's own handler, which only knows list order
    const onKey = (e: KeyboardEvent) => {
      const dir = KEYS[e.key];
      if (!dir || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
      const horizontal = dir === "left" || dir === "right";
      if (horizontal && !sideways) return;
      if (keyIsTaken(e.target as HTMLElement | null, horizontal)) return;
      const { tiles, selectedId: id, onSelect: select } = nav.current;
      if (id == null || !tiles.some((t) => t.item.id === id)) return;
      e.preventDefault();
      e.stopPropagation();
      const next = neighbour(tiles, id, dir);
      if (next) select(next.item.id);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [sideways]);

  return (
    <div
      ref={boxRef}
      role="listbox"
      aria-label="Clipboard history"
      tabIndex={0}
      aria-activedescendant={selectedId == null ? undefined : `clip-${selectedId}`}
      className={`min-h-0 flex-1 overflow-y-auto focus-visible:-outline-offset-2 ${className ?? ""}`}
      onScroll={(e) => setTop(Math.floor(e.currentTarget.scrollTop / STEP) * STEP)}
    >
      <div ref={sizerRef} className="relative w-full" style={{ height: placed.height }}>
        {shown.labels.map((l) => (
          <div
            key={`l:${l.key}`}
            role="presentation"
            className="absolute flex h-6 items-center"
            style={{ left: l.x, top: l.y, width: l.w }}
          >
            {renderLabel ? renderLabel(l.title, l.detail) : l.title}
          </div>
        ))}
        {shown.tiles.map((t) => (
          <div
            key={t.item.id}
            className="absolute"
            style={{ left: t.x, top: t.y, width: t.w, height: t.h }}
          >
            {renderTile(t)}
          </div>
        ))}
      </div>
    </div>
  );
}

