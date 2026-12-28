import type { ClipboardItem } from "./types";
import { dayLabel, sourceLabel } from "./itemMeta";
import { groupItems, isImageItem, isVideoItem } from "../components/itemParts";

/** Where every clip sits in a view. Plain numbers, so a view only draws what is on screen. */
export interface Placed {
  item: ClipboardItem;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Label {
  key: string;
  x: number;
  y: number;
  w: number;
  title: string;
  detail?: string;
}

export interface Layout {
  tiles: Placed[];
  labels: Label[];
  height: number;
}

export type Direction = "up" | "down" | "left" | "right";

const PAD = 12;
const GAP = 8;

const isMedia = (item: ClipboardItem) => isImageItem(item) || isVideoItem(item);

/** One column of single-line rows under day headings. */
export function splitLayout(items: ClipboardItem[], width: number, now: number, rowH: number): Layout {
  const tiles: Placed[] = [];
  const labels: Label[] = [];
  let y = PAD / 2;
  for (const group of groupItems(items, true, now)) {
    labels.push({ key: group.key, x: 0, y, w: width, title: group.label ?? "" });
    y += 26;
    for (const item of group.items) {
      tiles.push({ item, x: 0, y, w: width, h: rowH });
      y += rowH;
    }
    y += 10;
  }
  return { tiles, labels, height: y };
}

const WALL_ROW = 98;
/** How many rows back a small tile may go to fill a hole, so new clips stay near the top. */
const WALL_LOOKBACK = 6;

/** A mosaic: pictures and clips take 2×2 cells (tall ones 1×2), everything else one. */
export function wallLayout(items: ClipboardItem[], width: number, scale = 1): Layout {
  if (width <= 0) return { tiles: [], labels: [], height: 0 };
  let cols = Math.max(2, Math.floor((width + GAP) / (150 * scale + GAP)));
  const span = (item: ClipboardItem) => {
    if (!isMedia(item)) return { c: 1, r: 1 };
    const tall = !!item.width && !!item.height && item.height > item.width * 1.2;
    return { c: tall ? 1 : 2, r: 2 };
  };
  // With nothing but wide tiles an odd column would stay empty
  if (cols % 2 === 1 && items.every((i) => span(i).c === 2)) cols -= 1;
  const colW = (width - GAP * (cols - 1)) / cols;
  const rowH = Math.round(WALL_ROW * scale);

  const taken: boolean[][] = [];
  const free = (row: number, col: number, c: number, r: number) => {
    for (let i = row; i < row + r; i++) {
      for (let j = col; j < col + c; j++) if (taken[i]?.[j]) return false;
    }
    return true;
  };
  const tiles: Placed[] = [];
  let lastRow = 0;
  let rows = 0;
  for (const item of items) {
    const { c, r } = span(item);
    let row = Math.max(0, lastRow - WALL_LOOKBACK);
    let col = -1;
    for (; col < 0; row++) {
      for (let j = 0; j + c <= cols; j++) {
        if (free(row, j, c, r)) {
          col = j;
          break;
        }
      }
      if (col >= 0) break;
    }
    for (let i = row; i < row + r; i++) {
      taken[i] ??= [];
      for (let j = col; j < col + c; j++) taken[i][j] = true;
    }
    lastRow = Math.max(lastRow, row);
    rows = Math.max(rows, row + r);
    tiles.push({
      item,
      x: col * (colW + GAP),
      y: PAD + row * (rowH + GAP),
      w: colW * c + GAP * (c - 1),
      h: rowH * r + GAP * (r - 1),
    });
  }
  return { tiles, labels: [], height: PAD * 2 + rows * (rowH + GAP) };
}

export interface Session {
  key: string;
  title: string;
  detail: string;
  items: ClipboardItem[];
}

const SESSION_GAP_MS = 30 * 60_000;

const clock = (iso: string) =>
  new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** Clips copied from one app without a long break. Pinned clips keep their own group on top. */
export function sessions(items: ClipboardItem[], now: number): Session[] {
  const out: Session[] = [];
  for (const group of groupItems(items, true, now)) {
    if (!group.dated) {
      out.push({ key: group.key, title: group.label ?? "Pinned", detail: "", items: group.items });
      continue;
    }
    let run: ClipboardItem[] = [];
    const close = () => {
      if (!run.length) return;
      const first = clock(run[run.length - 1].createdAt);
      const last = clock(run[0].createdAt);
      const day = dayLabel(run[0].createdAt, now);
      const when = first === last ? first : `${first}–${last}`;
      out.push({
        key: `s${run[0].id}`,
        title: sourceLabel(run[0]) ?? "Unknown app",
        detail: day === "Today" ? when : `${day} ${when}`,
        items: run,
      });
      run = [];
    };
    for (const item of group.items) {
      const prev = run[run.length - 1];
      if (
        prev &&
        (sourceLabel(prev) !== sourceLabel(item) ||
          Date.parse(prev.createdAt) - Date.parse(item.createdAt) > SESSION_GAP_MS)
      ) {
        close();
      }
      run.push(item);
    }
    close();
  }
  return out;
}

/** Sessions as groups of equal cards; short sessions share a line. */
export function timelineLayout(list: Session[], width: number, scale = 1): Layout {
  if (width <= 0) return { tiles: [], labels: [], height: 0 };
  const cols = Math.max(2, Math.floor((width + GAP) / (170 * scale + GAP)));
  const colW = (width - GAP * (cols - 1)) / cols;
  const cardH = Math.round(112 * scale);
  const tiles: Placed[] = [];
  const labels: Label[] = [];
  let bandY = PAD / 2;
  let bandRows = 0;
  let col = 0;
  for (const session of list) {
    const n = session.items.length;
    if (col > 0 && col + n > cols) {
      bandY += 28 + bandRows * (cardH + GAP) + 10;
      bandRows = 0;
      col = 0;
    }
    const span = Math.min(n, cols);
    const start = col;
    labels.push({
      key: session.key,
      x: start * (colW + GAP),
      y: bandY,
      w: span * colW + (span - 1) * GAP,
      title: session.title,
      detail: session.detail,
    });
    session.items.forEach((item, i) => {
      tiles.push({
        item,
        x: (start + (i % cols)) * (colW + GAP),
        y: bandY + 28 + Math.floor(i / cols) * (cardH + GAP),
        w: colW,
        h: cardH,
      });
    });
    bandRows = Math.max(bandRows, Math.ceil(n / cols));
    col = start + span;
  }
  return { tiles, labels, height: bandY + 28 + bandRows * (cardH + GAP) + PAD };
}

/** The tile an arrow key leads to: the nearest one in that direction, or null at the edge. */
export function neighbour(tiles: Placed[], id: number, dir: Direction): Placed | null {
  const at = tiles.findIndex((t) => t.item.id === id);
  if (at < 0) return null;
  const cur = tiles[at];
  const sideways = dir === "left" || dir === "right";
  let best: Placed | null = null;
  let bestScore = Infinity;
  for (const t of tiles) {
    if (t === cur) continue;
    const away =
      dir === "down"
        ? t.y - (cur.y + cur.h)
        : dir === "up"
          ? cur.y - (t.y + t.h)
          : dir === "right"
            ? t.x - (cur.x + cur.w)
            : cur.x - (t.x + t.w);
    if (away < -1) continue;
    // How far the tile is off to the side: 0 when it lines up with the current one
    const off = sideways
      ? Math.max(0, t.y - (cur.y + cur.h) + 1, cur.y - (t.y + t.h) + 1)
      : Math.max(0, t.x - (cur.x + cur.w) + 1, cur.x - (t.x + t.w) + 1);
    if (sideways && off > 0) continue;
    const drift = sideways ? Math.abs(t.y - cur.y) : Math.abs(t.x - cur.x);
    const score = away + off * 2 + drift * 0.01;
    if (score < bestScore) {
      best = t;
      bestScore = score;
    }
  }
  // At the end of a line, left and right carry on in reading order
  if (!best && sideways) return tiles[at + (dir === "right" ? 1 : -1)] ?? null;
  return best;
}
