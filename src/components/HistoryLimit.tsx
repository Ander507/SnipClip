import { useEffect, useState } from "react";
import { librarySize } from "../lib/api";
import { HISTORY_STEPS } from "../lib/settings";

function diskSize(bytes: number): string {
  const mb = bytes / 1024 / 1024;
  if (mb >= 1000) return `${(mb / 1024).toFixed(1)} GB`;
  return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
}

export function HistoryLimit({ value, onChange }: { value: number; onChange: (value: number) => void }) {
  const [size, setSize] = useState<number | null>(null);
  useEffect(() => {
    let gone = false;
    void librarySize()
      .then((bytes) => {
        if (!gone) setSize(bytes);
      })
      .catch(console.error);
    return () => {
      gone = true;
    };
  }, []);

  // A limit chosen in an older version can lie between two steps; it stays until this is moved
  const above = HISTORY_STEPS.findIndex((step) => step >= value);
  const position = above < 0 ? HISTORY_STEPS.length - 1 : above;

  return (
    <div className="rounded-lg border border-line bg-raised px-4 py-3">
      <div className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <span className="block text-[13px] text-fg-secondary">Clips to keep</span>
          <span id="history-limit-note" className="block text-[11px] text-fg-muted">
            Beyond this, the oldest go first. Pinned clips are not counted. Pictures take the most space.
          </span>
        </div>
        <span className="shrink-0 font-mono text-[12px] text-fg-muted">{value.toLocaleString()}</span>
      </div>
      <input
        type="range"
        min={0}
        max={HISTORY_STEPS.length - 1}
        step={1}
        value={position}
        aria-label="Clips to keep"
        aria-describedby="history-limit-note"
        aria-valuetext={`${value.toLocaleString()} clips`}
        onChange={(e) => onChange(HISTORY_STEPS[Number(e.target.value)])}
        className="mt-3 h-1.5 w-full cursor-pointer accent-accent"
      />
      {size !== null && (
        <p className="mt-2 text-[11px] text-fg-muted">Your library uses {diskSize(size)} on this PC, without recordings.</p>
      )}
    </div>
  );
}
