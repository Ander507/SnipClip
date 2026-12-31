import { useEffect, useState } from "react";
import { Film, Play } from "lucide-react";
import type { ClipboardItem } from "../../lib/types";
import { getItem } from "../../lib/api";
import { dateInWords, sourceLabel } from "../../lib/itemMeta";
import { useItemThumbnail, useVideoPoster } from "../../lib/thumbnails";
import { CodePreview } from "../CodePreview";
import { formatDuration, imageFallback } from "../itemParts";
import { ClipBar, ClipEditor } from "./ClipBar";
import { clipFacts, type ClipActions } from "./clipFacts";

/** Colouring long code is slow, and so is laying out a megabyte of text. */
const MAX_COLOURED = 20_000;
const MAX_SHOWN = 100_000;

const copiedAt = (iso: string) => {
  const d = new Date(iso);
  return `${dateInWords(d, { dateStyle: "medium" })}, ${d.toLocaleTimeString([], { timeStyle: "short" })}`;
};

/** The whole text of a clip; the list only carries the first part of long ones. */
function useFullItem(item: ClipboardItem): { item: ClipboardItem; loading: boolean } {
  const [full, setFull] = useState<ClipboardItem | null>(null);
  useEffect(() => {
    setFull(null);
    if (!item.contentTruncated) return;
    let gone = false;
    // Short wait, so holding an arrow key doesn't load every clip on the way
    const timer = window.setTimeout(() => {
      getItem(item.id)
        .then((it) => !gone && setFull(it))
        .catch(console.error);
    }, 80);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [item.id, item.content, item.contentTruncated]);
  const ready = full && full.id === item.id ? full : null;
  return { item: ready ?? item, loading: item.contentTruncated === true && !ready };
}

function Detail({ name, value }: { name: string; value: string | null }) {
  if (!value) return null;
  return (
    <div className="flex gap-3 text-[12px] leading-5">
      <dt className="w-16 shrink-0 text-fg-muted">{name}</dt>
      <dd className="min-w-0 break-words text-fg-secondary">{value}</dd>
    </div>
  );
}

function Media({ item, onOpen }: { item: ClipboardItem; onOpen: () => void }) {
  const video = clipFacts(item).kind === "video";
  const thumb = useItemThumbnail(item.id, 720, imageFallback(item), !video);
  const poster = useVideoPoster(item.content, video);
  const src = video ? poster.src : thumb;
  return (
    <button
      type="button"
      onClick={onOpen}
      title={video ? "Play (Space)" : "Open (Space)"}
      className="relative flex h-full w-full items-center justify-center"
    >
      {src ? (
        <img
          src={src}
          alt={item.contentType}
          draggable={false}
          className="max-h-full max-w-full rounded-md object-contain"
        />
      ) : (
        <Film size={28} className="text-fg-muted" />
      )}
      {video && (
        <span className="absolute flex h-12 w-12 items-center justify-center rounded-full bg-black/60 text-white">
          <Play size={20} fill="currentColor" />
        </span>
      )}
      {video && poster.durationSec != null && (
        <span className="absolute bottom-2 right-2 rounded-sm bg-black/70 px-1.5 py-0.5 text-[11px] tabular-nums text-white">
          {formatDuration(poster.durationSec)}
        </span>
      )}
    </button>
  );
}

export function ClipPreview({
  item: listed,
  actions,
  pasteInto,
  ocrAvailable,
}: {
  item: ClipboardItem | null;
  actions: ClipActions;
  pasteInto: string | null;
  ocrAvailable: boolean;
}) {
  return (
    <section
      aria-label="Preview"
      className="flex min-w-0 flex-1 flex-col border-l border-line bg-raised"
    >
      {listed ? (
        <Shown key={listed.id} listed={listed} actions={actions} pasteInto={pasteInto} ocrAvailable={ocrAvailable} />
      ) : (
        <p className="m-auto px-8 text-center text-[13px] text-fg-muted">Select a clip to see it here.</p>
      )}
    </section>
  );
}

function Shown({
  listed,
  actions,
  pasteInto,
  ocrAvailable,
}: {
  listed: ClipboardItem;
  actions: ClipActions;
  pasteInto: string | null;
  ocrAvailable: boolean;
}) {
  const [editing, setEditing] = useState(false);
  const { item, loading } = useFullItem(listed);
  const facts = clipFacts(item);
  const media = facts.kind === "image" || facts.kind === "video";
  const text = facts.body.slice(0, MAX_SHOWN);

  if (editing) {
    return (
      <ClipEditor
        item={listed}
        onSave={(content) => actions.update(listed.id, content)}
        onClose={() => setEditing(false)}
        className="h-full p-3"
      />
    );
  }
  return (
    <>
      <div className="min-h-0 flex-1 overflow-auto bg-inset p-4">
        {media ? (
          <Media item={listed} onOpen={() => actions.open(listed.id)} />
        ) : facts.kind === "code" && text.length <= MAX_COLOURED ? (
          <CodePreview content={text} maxLines={2000} />
        ) : (
          <pre className="whitespace-pre-wrap break-words font-sans text-[13px] leading-5 text-fg">
            {facts.mathResult ? `${facts.body}\n= ${facts.mathResult}` : text}
          </pre>
        )}
        {facts.original && (
          <p className="mt-4 whitespace-pre-wrap break-words border-t border-line pt-3 text-[12px] leading-5 text-fg-muted">
            {facts.original}
          </p>
        )}
        {loading && <p className="mt-2 text-[12px] text-fg-muted">Loading the rest…</p>}
        {facts.body.length > MAX_SHOWN && (
          <p className="mt-2 text-[12px] text-fg-muted">
            Showing the first {MAX_SHOWN.toLocaleString()} characters. Copy and paste use all of it.
          </p>
        )}
      </div>
      <dl className="shrink-0 border-t border-line px-4 py-3">
        <Detail name="Type" value={[facts.kindLabel, facts.size].filter(Boolean).join(", ")} />
        <Detail name="Copied" value={copiedAt(item.createdAt)} />
        <Detail name="From" value={sourceLabel(item)} />
      </dl>
      <div className="shrink-0 border-t border-line p-2">
        <ClipBar
          item={listed}
          actions={actions}
          pasteInto={pasteInto}
          ocrAvailable={ocrAvailable}
          onEdit={() => setEditing(true)}
        />
      </div>
    </>
  );
}
