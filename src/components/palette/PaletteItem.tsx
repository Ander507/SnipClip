import type { MouseEvent } from "react";
import clsx from "clsx";
import { Pin } from "lucide-react";
import type { ClipboardItem } from "../../lib/types";
import { parseMathContent } from "../../lib/mathContent";
import { dimensionsLabel, shortWhen, sourceLabel } from "../../lib/itemMeta";
import { useItemThumbnail } from "../../lib/thumbnails";
import { TypeIcon, coverEdge } from "../itemParts";

export function isImageItem(item: ClipboardItem): boolean {
  return item.contentType === "image" || item.contentType === "screenshot";
}

/** "Screenshot · 1920×1080", "Image from Chrome · 640×480". */
function imageTitle(item: ClipboardItem): string {
  const kind = item.contentType === "screenshot" ? "Screenshot" : "Image";
  const source = sourceLabel(item);
  return [source ? `${kind} from ${source}` : kind, dimensionsLabel(item)]
    .filter(Boolean)
    .join(" · ");
}

function resultLabel(item: ClipboardItem): string {
  if (isImageItem(item)) return imageTitle(item);
  if (item.contentType === "math") {
    const { expression } = parseMathContent(item.content || "", item.preview || "");
    return expression || item.preview || item.content || "Equation";
  }
  return item.preview || item.content || "Untitled";
}

const THUMB_W = 64;
const THUMB_H = 40;

export interface PaletteItemProps {
  item: ClipboardItem;
  index: number;
  selected: boolean;
  /** Position in the pick list, or -1. */
  pickOrder: number;
  showImages: boolean;
  now: number;
  onHover: () => void;
  onClick: (e: MouseEvent) => void;
  onTogglePin: (e: MouseEvent) => void;
}

export function PaletteItem({
  item,
  index,
  selected,
  pickOrder,
  showImages,
  now,
  onHover,
  onClick,
  onTogglePin,
}: PaletteItemProps) {
  const isImage = isImageItem(item);
  const dataPreview = item.preview?.startsWith("data:image") ? item.preview : null;
  const thumb = useItemThumbnail(
    item.id,
    coverEdge(item, THUMB_W, THUMB_H),
    dataPreview,
    isImage && showImages
  );
  const math =
    item.contentType === "math"
      ? parseMathContent(item.content || "", item.preview || "")
      : null;
  const when = shortWhen(item.createdAt, now);
  const label = resultLabel(item).trim();

  return (
    <div
      data-index={index}
      role="option"
      id={`popup-clip-${item.id}`}
      aria-selected={selected}
      title={isImage ? undefined : label.slice(0, 600)}
      className={clsx(
        "group flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2 text-left",
        isImage && showImages ? "h-12" : "h-9",
        pickOrder >= 0 || selected ? "bg-accent-soft text-fg" : "text-fg-secondary"
      )}
      onMouseEnter={onHover}
      onClick={onClick}
    >
      {isImage && showImages && thumb ? (
        <img
          src={thumb}
          alt=""
          draggable={false}
          className="shrink-0 rounded-sm bg-inset object-cover"
          style={{ width: THUMB_W, height: THUMB_H }}
        />
      ) : (
        <span className={clsx("flex w-5 shrink-0 justify-center", selected ? "text-accent-text" : "text-fg-muted")}>
          <TypeIcon type={item.contentType} size={15} />
        </span>
      )}
      <span className="min-w-0 flex-1 truncate text-[13px]">
        {label}
        {math?.result && <span className="text-accent-text"> = {math.result}</span>}
      </span>
      <button
        type="button"
        tabIndex={-1}
        title={item.isPinned ? "Unpin" : "Pin"}
        aria-label={item.isPinned ? "Unpin" : "Pin"}
        className={clsx(
          "flex h-6 w-6 shrink-0 items-center justify-center rounded-md hover:bg-hover",
          item.isPinned ? "text-accent-text" : "text-fg-muted",
          !item.isPinned && !selected && "hidden"
        )}
        onClick={onTogglePin}
      >
        <Pin size={12} fill={item.isPinned ? "currentColor" : "none"} />
      </button>
      <time
        dateTime={item.createdAt}
        title={sourceLabel(item) ? `Copied from ${sourceLabel(item)}` : undefined}
        className={clsx("shrink-0 text-[11px] tabular-nums", selected ? "text-fg" : "text-fg-muted")}
      >
        {when}
      </time>
      <span className="flex w-5 shrink-0 justify-center">
        {pickOrder >= 0 ? (
          <span className="flex h-5 w-5 items-center justify-center rounded-full bg-accent text-[11px] font-semibold text-accent-fg">
            {pickOrder + 1}
          </span>
        ) : (
          index < 9 && (
            <kbd
              title={`Ctrl+${index + 1} pastes this clip`}
              className={clsx(
                "flex h-5 w-5 items-center justify-center rounded-sm border border-line-strong font-sans text-[11px] tabular-nums",
                selected ? "text-fg" : "text-fg-muted"
              )}
            >
              {index + 1}
            </kbd>
          )
        )}
      </span>
    </div>
  );
}
