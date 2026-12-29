import clsx from "clsx";
import { Columns2, Grid2x2, GalleryHorizontalEnd, Rows3 } from "lucide-react";
import type { LibraryView } from "../lib/uiPrefs";

export const LIBRARY_VIEWS: { id: LibraryView; label: string; hint: string; Icon: typeof Rows3 }[] = [
  { id: "split", label: "Split", hint: "a list with a preview beside it", Icon: Columns2 },
  { id: "wall", label: "Wall", hint: "everything as tiles", Icon: Grid2x2 },
  { id: "timeline", label: "Timeline", hint: "grouped by when and where you copied", Icon: GalleryHorizontalEnd },
  { id: "cards", label: "Cards", hint: "the list from version 1", Icon: Rows3 },
];

export function ViewSwitch({ value, onChange }: { value: LibraryView; onChange: (v: LibraryView) => void }) {
  return (
    <div role="group" aria-label="Library view" className="flex h-9 shrink-0 items-center gap-0.5 rounded-lg border border-line bg-inset p-0.5">
      {LIBRARY_VIEWS.map(({ id, label, hint, Icon }) => (
        <button
          key={id}
          type="button"
          title={`${label}: ${hint}`}
          aria-label={`${label} view`}
          aria-pressed={value === id}
          onClick={() => onChange(id)}
          className={clsx(
            "flex h-full w-8 items-center justify-center rounded-md transition-colors",
            value === id ? "bg-accent-soft text-accent-text" : "text-fg-muted hover:bg-hover hover:text-fg"
          )}
        >
          <Icon size={15} />
        </button>
      ))}
    </div>
  );
}
