import clsx from "clsx";
import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import {
  ClipboardPaste,
  Copy,
  ExternalLink,
  FolderOpen,
  Languages,
  Maximize2,
  Pencil,
  Pin,
  ScanText,
  Sigma,
  Trash2,
} from "lucide-react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { ClipboardItem } from "../../lib/types";
import { getItem } from "../../lib/api";
import { canEditText, clipFacts, type ClipActions } from "./clipFacts";

function BarButton({
  label,
  hint,
  icon,
  onClick,
  tone = "plain",
  pressed,
}: {
  label: string;
  hint?: string;
  icon: ReactNode;
  onClick: () => void;
  tone?: "primary" | "plain" | "danger";
  pressed?: boolean;
}) {
  return (
    <button
      type="button"
      title={hint ?? label}
      aria-label={label}
      aria-pressed={pressed}
      onClick={onClick}
      className={clsx(
        "flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-[12px] font-medium transition-colors",
        tone === "primary" && "bg-accent text-accent-fg hover:brightness-110",
        tone === "plain" && "text-fg-secondary hover:bg-hover hover:text-fg",
        tone === "danger" && "text-fg-secondary hover:bg-hover hover:text-danger"
      )}
    >
      {icon}
      <span>{label}</span>
    </button>
  );
}

/** Everything that can be done with one clip, as labelled buttons. */
export function ClipBar({
  item,
  actions,
  pasteInto,
  ocrAvailable,
  onEdit,
}: {
  item: ClipboardItem;
  actions: ClipActions;
  /** App that Enter pastes into; null when Enter only copies. */
  pasteInto: string | null;
  ocrAvailable: boolean;
  onEdit: () => void;
}) {
  const facts = clipFacts(item);
  const video = facts.kind === "video";
  return (
    <div className="flex flex-wrap items-center gap-1" role="toolbar" aria-label="Clip actions">
      {pasteInto ? (
        <>
          <BarButton
            tone="primary"
            label="Paste"
            hint={`Paste into ${pasteInto} (Enter)`}
            icon={<ClipboardPaste size={14} />}
            onClick={() => actions.primary(item.id)}
          />
          <BarButton label="Copy" hint="Copy (Ctrl+Enter)" icon={<Copy size={14} />} onClick={() => actions.copy(item.id)} />
        </>
      ) : (
        <BarButton
          tone="primary"
          label="Copy"
          hint="Copy (Enter)"
          icon={<Copy size={14} />}
          onClick={() => actions.copy(item.id)}
        />
      )}
      {(video || facts.kind === "image") && (
        <BarButton
          label={video ? "Play" : "Open"}
          hint={`${video ? "Play" : "Open"} (Space)`}
          icon={<Maximize2 size={14} />}
          onClick={() => actions.open(item.id)}
        />
      )}
      {canEditText(facts) && <BarButton label="Edit" icon={<Pencil size={14} />} onClick={onEdit} />}
      {video && <BarButton label="Edit" hint="Trim and export" icon={<Pencil size={14} />} onClick={() => actions.editVideo(item.id)} />}
      {facts.href && (
        <BarButton
          label="Open link"
          hint="Open in browser"
          icon={<ExternalLink size={14} />}
          onClick={() => facts.href && actions.openLink(facts.href)}
        />
      )}
      {facts.kind === "image" && ocrAvailable && (
        <BarButton
          label="Copy text"
          hint="Copy the text in this picture"
          icon={<ScanText size={14} />}
          onClick={() => actions.extractText(item.id)}
        />
      )}
      {facts.mathResult && (
        <BarButton label="Copy result" icon={<Sigma size={14} />} onClick={() => actions.copyMathResult(item.id)} />
      )}
      {facts.original && (
        <BarButton label="Copy original" icon={<Languages size={14} />} onClick={() => actions.copyOriginal(item.id)} />
      )}
      {video && (
        <BarButton
          label="Folder"
          hint="Show in folder"
          icon={<FolderOpen size={14} />}
          onClick={() => void revealItemInDir(item.content).catch(console.error)}
        />
      )}
      <BarButton
        label={item.isPinned ? "Unpin" : "Pin"}
        hint={`${item.isPinned ? "Unpin" : "Pin"} (Ctrl+P)`}
        pressed={item.isPinned}
        icon={<Pin size={14} className={item.isPinned ? "text-accent-text" : undefined} />}
        onClick={() => actions.pin(item.id)}
      />
      <BarButton
        tone="danger"
        label="Remove"
        hint={video ? "Remove from library. The file stays (Shift+Del deletes it)" : "Remove (Del)"}
        icon={<Trash2 size={14} />}
        onClick={() => actions.remove(item.id)}
      />
    </div>
  );
}

/** Text box for changing a clip. Loads the whole text first when the list only has the start. */
export function ClipEditor({
  item,
  onSave,
  onClose,
  className,
}: {
  item: ClipboardItem;
  onSave: (content: string) => void;
  onClose: () => void;
  className?: string;
}) {
  const [original, setOriginal] = useState<string | null>(item.contentTruncated ? null : item.content);
  const [draft, setDraft] = useState(original ?? "");
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (!item.contentTruncated) return;
    let gone = false;
    getItem(item.id)
      .then((full) => {
        if (gone) return;
        if (!full) return setFailed(true);
        setOriginal(full.content);
        setDraft(full.content);
      })
      .catch(() => !gone && setFailed(true));
    return () => {
      gone = true;
    };
    // The parent keys this by clip, so it only ever loads one
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const save = () => {
    if (original == null || !draft.trim()) return;
    if (draft !== original) onSave(draft);
    onClose();
  };

  if (original == null) {
    return (
      <p className="p-4 text-[12px] text-fg-muted">
        {failed ? "The full text could not be loaded, so it can't be edited." : "Loading…"}
      </p>
    );
  }
  return (
    <div className={clsx("flex min-h-0 flex-col gap-2", className)}>
      <textarea
        autoFocus
        aria-label="Edit text"
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Escape") {
            e.preventDefault();
            onClose();
          } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            save();
          }
        }}
        className="min-h-24 w-full flex-1 resize-none rounded-md border border-line-strong bg-inset p-3 font-mono text-[12px] leading-5 text-fg outline-none focus:border-accent focus:ring-2 focus:ring-accent/25"
      />
      <div className="flex shrink-0 items-center gap-1">
        <button
          type="button"
          disabled={!draft.trim()}
          title="Save (Ctrl+Enter)"
          onClick={save}
          className="h-8 rounded-md bg-accent px-3 text-[12px] font-medium text-accent-fg hover:brightness-110 disabled:opacity-40"
        >
          Save
        </button>
        <button
          type="button"
          title="Cancel (Esc)"
          onClick={onClose}
          className="h-8 rounded-md px-3 text-[12px] font-medium text-fg-secondary hover:bg-hover"
        >
          Cancel
        </button>
      </div>
    </div>
  );
}
