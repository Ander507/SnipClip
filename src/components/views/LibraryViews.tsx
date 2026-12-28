import { useCallback, useMemo, useState } from "react";
import type { ClipboardItem } from "../../lib/types";
import type { Density, ThumbSize } from "../../lib/uiPrefs";
import { dayLabel, useNow } from "../../lib/itemMeta";
import {
  sessions,
  splitLayout,
  timelineLayout,
  wallLayout,
  type Placed,
} from "../../lib/viewLayout";
import { isImageItem, isVideoItem } from "../itemParts";
import { ClipBar, ClipEditor } from "./ClipBar";
import { ClipPreview } from "./ClipPreview";
import { ClipRow, ClipTile } from "./ClipTile";
import { TileCanvas } from "./TileCanvas";
import { clipFacts, type ClipActions } from "./clipFacts";

export interface ViewProps {
  items: ClipboardItem[];
  selectedId: number | null;
  actions: ClipActions;
  pasteInto: string | null;
  ocrAvailable: boolean;
  onEndReached: () => void;
}

const ROW_HEIGHT: Record<Density, number> = { compact: 34, comfortable: 40, spacious: 48 };
const TILE_SCALE: Record<ThumbSize, number> = { small: 0.85, medium: 1, large: 1.35 };

/** Double-click opens pictures and recordings, and copies the rest. */
function useActivate(actions: ClipActions) {
  return useCallback(
    (item: ClipboardItem) =>
      isImageItem(item) || isVideoItem(item) ? actions.open(item.id) : actions.copy(item.id),
    [actions]
  );
}

function Heading({ title, detail }: { title: string; detail?: string }) {
  return (
    <p className="flex min-w-0 items-baseline gap-2 px-1 text-[12px]">
      <span className="truncate font-semibold text-fg-secondary">{title}</span>
      {detail && <span className="shrink-0 tabular-nums text-fg-muted">{detail}</span>}
    </p>
  );
}

const heading = (title: string, detail?: string) => <Heading title={title} detail={detail} />;

export function SplitView({ items, selectedId, actions, pasteInto, ocrAvailable, onEndReached, density }: ViewProps & { density: Density }) {
  const now = useNow();
  const today = new Date(now).toDateString();
  const activate = useActivate(actions);
  // Headings only move at midnight; don't lay everything out again on every clock tick
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const layout = useCallback((w: number) => splitLayout(items, w, now, ROW_HEIGHT[density]), [items, today, density]);
  const selected = items.find((i) => i.id === selectedId) ?? null;
  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex w-[42%] min-w-[220px] max-w-[400px] shrink-0 flex-col">
        <TileCanvas
          layout={layout}
          sideways={false}
          selectedId={selectedId}
          onSelect={actions.select}
          onEndReached={onEndReached}
          className="px-2"
          renderLabel={heading}
          renderTile={({ item }) => (
            <ClipRow
              item={item}
              selected={item.id === selectedId}
              now={now}
              dated={!item.isPinned}
              onSelect={actions.select}
              onActivate={activate}
            />
          )}
        />
      </div>
      <ClipPreview item={selected} actions={actions} pasteInto={pasteInto} ocrAvailable={ocrAvailable} />
    </div>
  );
}

/** Actions for the selected tile, under the wall and the timeline. */
function SelectionBar({ items, selectedId, actions, pasteInto, ocrAvailable }: Omit<ViewProps, "onEndReached">) {
  const [editingId, setEditingId] = useState<number | null>(null);
  const item = items.find((i) => i.id === selectedId);
  if (!item) return null;
  return (
    <div className="shrink-0 border-t border-line bg-raised px-3 py-2">
      {editingId === item.id ? (
        <ClipEditor
          key={item.id}
          item={item}
          onSave={(content) => actions.update(item.id, content)}
          onClose={() => setEditingId(null)}
          className="h-52"
        />
      ) : (
        <div className="flex items-center gap-3">
          <p className="hidden min-w-0 flex-1 truncate text-[12px] text-fg-muted min-[900px]:block">
            {clipFacts(item).title}
          </p>
          <ClipBar
            item={item}
            actions={actions}
            pasteInto={pasteInto}
            ocrAvailable={ocrAvailable}
            onEdit={() => setEditingId(item.id)}
          />
        </div>
      )}
    </div>
  );
}

export function WallView({ thumbSize, ...props }: ViewProps & { thumbSize: ThumbSize }) {
  const { items, selectedId, actions, onEndReached } = props;
  const now = useNow();
  const activate = useActivate(actions);
  const layout = useCallback((w: number) => wallLayout(items, w, TILE_SCALE[thumbSize]), [items, thumbSize]);
  return (
    <>
      <TileCanvas
        layout={layout}
        selectedId={selectedId}
        onSelect={actions.select}
        onEndReached={onEndReached}
        className="px-4"
        renderTile={({ item, w, h }: Placed) => (
          <ClipTile
            item={item}
            w={w}
            h={h}
            selected={item.id === selectedId}
            now={now}
            dated={false}
            onSelect={actions.select}
            onActivate={activate}
          />
        )}
      />
      <SelectionBar {...props} />
    </>
  );
}

interface Hour {
  key: string;
  day: string;
  label: string;
  count: number;
  firstId: number;
}

function hoursOf(items: ClipboardItem[], now: number): Hour[] {
  const out: Hour[] = [];
  for (const item of items) {
    if (item.isPinned) continue;
    const at = new Date(item.createdAt);
    const key = `${at.toDateString()} ${at.getHours()}`;
    const last = out[out.length - 1];
    if (last?.key === key) {
      last.count += 1;
      continue;
    }
    at.setMinutes(0, 0, 0);
    out.push({
      key,
      day: dayLabel(item.createdAt, now),
      label: at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }),
      count: 1,
      firstId: item.id,
    });
  }
  return out;
}

/** How busy each hour was; a click jumps there. */
function HourRail({ items, now, onJump }: { items: ClipboardItem[]; now: number; onJump: (id: number) => void }) {
  const hours = useMemo(() => hoursOf(items, now), [items, now]);
  const most = Math.max(1, ...hours.map((h) => h.count));
  return (
    <nav aria-label="Jump to an hour" className="hidden w-36 shrink-0 overflow-y-auto border-l border-line px-2 py-1.5 min-[900px]:block">
      {hours.map((h, i) => (
        <div key={`${h.key}:${h.firstId}`}>
          {hours[i - 1]?.day !== h.day && (
            <p className="px-1 pb-1 pt-2 text-[12px] font-semibold text-fg-secondary">{h.day}</p>
          )}
          <button
            type="button"
            title={`${h.count} ${h.count === 1 ? "clip" : "clips"}`}
            aria-label={`${h.day} ${h.label}, ${h.count} ${h.count === 1 ? "clip" : "clips"}`}
            onClick={() => onJump(h.firstId)}
            className="flex h-6 w-full items-center gap-2 rounded-sm px-1 text-[11px] tabular-nums text-fg-muted hover:bg-hover hover:text-fg"
          >
            <span className="w-9 shrink-0 text-left">{h.label}</span>
            <span aria-hidden className="h-2 rounded-xs bg-accent" style={{ width: `${Math.max(5, (h.count / most) * 62)}%` }} />
          </button>
        </div>
      ))}
    </nav>
  );
}

export function TimelineView({ thumbSize, ...props }: ViewProps & { thumbSize: ThumbSize }) {
  const { items, selectedId, actions, onEndReached } = props;
  const now = useNow();
  const today = new Date(now).toDateString();
  const activate = useActivate(actions);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const groups = useMemo(() => sessions(items, now), [items, today]);
  const layout = useCallback((w: number) => timelineLayout(groups, w, TILE_SCALE[thumbSize]), [groups, thumbSize]);
  return (
    <>
      <div className="flex min-h-0 flex-1">
        <TileCanvas
          layout={layout}
          selectedId={selectedId}
          onSelect={actions.select}
          onEndReached={onEndReached}
          className="min-w-0 px-4"
          renderLabel={heading}
          renderTile={({ item, w, h }: Placed) => (
            <ClipTile
              item={item}
              w={w}
              h={h}
              selected={item.id === selectedId}
              now={now}
              dated={!item.isPinned}
              onSelect={actions.select}
              onActivate={activate}
            />
          )}
        />
        <HourRail items={items} now={now} onJump={actions.select} />
      </div>
      <SelectionBar {...props} />
    </>
  );
}
