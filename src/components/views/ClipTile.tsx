import clsx from "clsx";
import { memo } from "react";
import type { CSSProperties } from "react";
import { Film, Pin, Play } from "lucide-react";
import type { ClipboardItem } from "../../lib/types";
import { sourceLabel } from "../../lib/itemMeta";
import { useItemThumbnail, useVideoPoster } from "../../lib/thumbnails";
import {
  TypeIcon,
  coverEdge,
  formatDuration,
  imageFallback,
  isImageItem,
  isVideoItem,
  itemTimeLabel,
} from "../itemParts";
import { clipFacts } from "./clipFacts";

interface Props {
  item: ClipboardItem;
  selected: boolean;
  now: number;
  /** The heading above already names the day. */
  dated: boolean;
  onSelect: (id: number) => void;
  onActivate: (item: ClipboardItem) => void;
}

const BADGE = "rounded-sm bg-black/70 px-1.5 py-0.5 text-[11px] leading-4 text-white";

/** Picture of an image or recording, filling its box. */
function Picture({ item, w, h }: { item: ClipboardItem; w: number; h: number }) {
  const image = isImageItem(item);
  const thumb = useItemThumbnail(item.id, coverEdge(item, w, h), imageFallback(item), image);
  const poster = useVideoPoster(item.content, !image);
  const src = image ? thumb : poster.src;
  return (
    <>
      {src ? (
        <img src={src} alt="" draggable={false} decoding="async" className="h-full w-full object-cover" />
      ) : (
        <span className="flex h-full w-full items-center justify-center bg-inset text-fg-muted">
          {image ? <TypeIcon type={item.contentType} size={16} /> : <Film size={16} />}
        </span>
      )}
      {!image && poster.durationSec != null && w > 60 && (
        <span className={clsx(BADGE, "absolute bottom-1.5 right-1.5 tabular-nums")}>
          {formatDuration(poster.durationSec)}
        </span>
      )}
    </>
  );
}

/** A clip as a tile: pictures fill it, text is shown as text. */
export const ClipTile = memo(function ClipTile({
  item,
  selected,
  now,
  dated,
  w,
  h,
  onSelect,
  onActivate,
}: Props & { w: number; h: number }) {
  const facts = clipFacts(item);
  const media = facts.kind === "image" || facts.kind === "video";
  const time = itemTimeLabel(item.createdAt, now, dated);
  const source = sourceLabel(item);

  return (
    <div
      role="option"
      id={`clip-${item.id}`}
      aria-selected={selected}
      aria-label={[facts.kindLabel, media ? facts.size : facts.title, source && `from ${source}`, time]
        .filter(Boolean)
        .join(", ")}
      data-id={item.id}
      onClick={() => onSelect(item.id)}
      onDoubleClick={() => onActivate(item)}
      className={clsx(
        "relative h-full w-full cursor-pointer overflow-hidden rounded-lg border bg-raised transition-colors",
        selected ? "border-accent ring-2 ring-accent" : "border-line hover:border-line-strong"
      )}
    >
      {media ? (
        <>
          <Picture item={item} w={w} h={h} />
          {facts.kind === "video" && (
            <span className="pointer-events-none absolute inset-0 flex items-center justify-center">
              <span className="flex h-9 w-9 items-center justify-center rounded-full bg-black/60 text-white">
                <Play size={15} fill="currentColor" />
              </span>
            </span>
          )}
          <span className={clsx(BADGE, "absolute bottom-1.5 left-1.5")}>{time}</span>
        </>
      ) : (
        <div className="flex h-full flex-col px-2.5 py-2">
          <p
            className={clsx(
              "line-clamp-(--lines) whitespace-pre-wrap break-words text-[12px] leading-[17px]",
              facts.kind === "code" && "font-mono text-[11px]",
              facts.kind === "link" ? "text-accent-text" : "text-fg"
            )}
            // Whole lines only: a line cut in half looks broken
            style={{ "--lines": Math.max(1, Math.floor((h - 38) / 17)) } as CSSProperties}
          >
            {facts.kind === "text" || facts.kind === "code" || facts.kind === "translated"
              ? facts.body.slice(0, 300).trim()
              : facts.title}
          </p>
          <p className="mt-auto flex shrink-0 items-center gap-1.5 truncate text-[11px] leading-4 text-fg-muted">
            <TypeIcon type={facts.kind} isCode={facts.kind === "code"} size={11} />
            <span className="truncate">{time}</span>
            {item.isPinned && <Pin size={11} className="ml-auto shrink-0 text-accent-text" aria-label="Pinned" />}
          </p>
        </div>
      )}
      {item.isPinned && media && (
        <span
          title="Pinned"
          className="absolute right-1.5 top-1.5 flex h-5 w-5 items-center justify-center rounded-sm bg-accent text-accent-fg"
        >
          <Pin size={11} />
        </span>
      )}
    </div>
  );
});

/** A clip as one line, for the list beside the preview. */
export const ClipRow = memo(function ClipRow({ item, selected, now, dated, onSelect, onActivate }: Props) {
  const facts = clipFacts(item);
  const media = isImageItem(item) || isVideoItem(item);
  return (
    <div
      role="option"
      id={`clip-${item.id}`}
      aria-selected={selected}
      data-id={item.id}
      onClick={() => onSelect(item.id)}
      onDoubleClick={() => onActivate(item)}
      className={clsx(
        "flex h-full w-full cursor-pointer items-center gap-2.5 rounded-md px-2 text-[13px]",
        selected ? "bg-accent-soft text-fg" : "text-fg-secondary hover:bg-hover"
      )}
    >
      <span
        className={clsx(
          "relative flex h-7 w-9 shrink-0 items-center justify-center overflow-hidden rounded-sm",
          media ? "bg-inset" : selected ? "text-accent-text" : "text-fg-muted"
        )}
      >
        {media ? (
          <Picture item={item} w={36} h={28} />
        ) : (
          <TypeIcon type={facts.kind} isCode={facts.kind === "code"} size={15} />
        )}
      </span>
      <span className={clsx("min-w-0 flex-1 truncate", facts.kind === "code" && "font-mono text-[12px]")}>
        {facts.title}
      </span>
      {item.isPinned && <Pin size={12} className="shrink-0 text-accent-text" aria-label="Pinned" />}
      <time
        dateTime={item.createdAt}
        title={new Date(item.createdAt).toLocaleString()}
        className="shrink-0 text-[11px] tabular-nums text-fg-muted"
      >
        {itemTimeLabel(item.createdAt, now, dated)}
      </time>
    </div>
  );
});
