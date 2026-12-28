import { useRef, useState } from "react";
import type { PointerEvent } from "react";
import { Rewind } from "lucide-react";
import { useAppStatus } from "../../lib/status";

const MIN_SECONDS = 5;

const span = (s: number) => (s < 60 ? `${s} s` : s % 60 ? `${Math.floor(s / 60)} min ${s % 60} s` : `${s / 60} min`);

/** Marks along the strip, close enough to count and never more than a dozen. */
function marks(total: number): number[] {
  const step = [5, 10, 30, 60, 120].find((s) => total / s <= 12) ?? 120;
  return Array.from({ length: Math.ceil(total / step) - 1 }, (_, i) => (i + 1) * step);
}

interface Props {
  enabled: boolean;
  /** How much the replay buffer holds. */
  bufferSeconds: number;
  hotkey: string;
  saving: boolean;
  onSave: (seconds: number) => void;
  onTurnOn: () => void;
}

/** The replay buffer as a strip that ends now: drag its edge to choose how much to keep. */
export function ReplayStrip({ enabled, bufferSeconds, hotkey, saving, onSave, onTurnOn }: Props) {
  const { status } = useAppStatus();
  const [chosen, setChosen] = useState<number | null>(null);
  const trackRef = useRef<HTMLDivElement>(null);
  const seconds = Math.min(bufferSeconds, Math.max(MIN_SECONDS, chosen ?? bufferSeconds));

  if (!enabled) {
    return (
      <div className="flex shrink-0 items-center justify-between gap-3 border-b border-line bg-raised px-4 py-2 text-[12px] text-fg-muted">
        <span>Instant replay is off. Turn it on to save what just happened on your screen.</span>
        <button
          type="button"
          onClick={onTurnOn}
          className="h-8 shrink-0 rounded-md border border-line-strong px-3 font-medium text-fg-secondary hover:bg-hover"
        >
          Set up replay
        </button>
      </div>
    );
  }

  const replay = status?.replay;
  const running = !!replay?.running;
  const buffered = Math.min(bufferSeconds, replay?.bufferedSecs ?? 0);
  const part = (s: number) => `${(s / bufferSeconds) * 100}%`;

  const drag = (e: PointerEvent<HTMLDivElement>) => {
    const box = trackRef.current?.getBoundingClientRect();
    if (!box?.width) return;
    const fromEnd = (box.right - e.clientX) / box.width;
    setChosen(Math.min(bufferSeconds, Math.max(MIN_SECONDS, Math.round(fromEnd * bufferSeconds))));
  };

  return (
    <div className="shrink-0 border-b border-line bg-raised px-4 py-2.5">
      <div className="flex items-center gap-3">
        <div
          ref={trackRef}
          role="slider"
          tabIndex={0}
          aria-label="Clip length"
          aria-valuemin={MIN_SECONDS}
          aria-valuemax={bufferSeconds}
          aria-valuenow={seconds}
          title="Drag to choose how much to keep"
          aria-valuetext={`Last ${span(seconds)}`}
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            drag(e);
          }}
          onPointerMove={(e) => e.currentTarget.hasPointerCapture(e.pointerId) && drag(e)}
          onKeyDown={(e) => {
            const step = { ArrowLeft: 1, ArrowDown: -1, ArrowRight: -1, ArrowUp: 1, PageUp: 10, PageDown: -10 }[e.key];
            if (!step) return;
            e.preventDefault();
            e.stopPropagation();
            setChosen(Math.min(bufferSeconds, Math.max(MIN_SECONDS, seconds + step)));
          }}
          className="relative h-9 min-w-0 flex-1 cursor-ew-resize touch-none overflow-hidden rounded-md border border-line bg-inset"
        >
          <span aria-hidden className="absolute inset-y-0 right-0 bg-hover" style={{ width: part(buffered) }} />
          <span
            aria-hidden
            className="absolute inset-y-0 right-0 bg-accent-soft"
            style={{ width: part(seconds) }}
          >
            <span className="absolute inset-y-0 left-0 flex w-3 items-center justify-center rounded-l-md bg-accent">
              <span className="h-3.5 w-0.5 rounded-full bg-accent-fg/70" />
            </span>
          </span>
          {marks(bufferSeconds).map((s) => (
            <span key={s} aria-hidden className="absolute bottom-0 h-2 w-px bg-fg-faint" style={{ right: part(s) }} />
          ))}
          <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center text-[12px] font-medium tabular-nums text-fg">
            Last {span(seconds)}
          </span>
        </div>
        <button
          type="button"
          disabled={saving || !running || buffered < 1}
          title={`Save the last ${span(seconds)}. ${hotkey} always saves ${span(bufferSeconds)}.`}
          onClick={() => onSave(seconds)}
          className="flex h-9 shrink-0 items-center gap-1.5 rounded-md bg-accent px-3 text-[12px] font-semibold text-accent-fg hover:brightness-110 disabled:opacity-40"
        >
          <Rewind size={14} />
          {saving ? "Saving…" : "Save clip"}
        </button>
      </div>
      {status && !running && (
        <p className="mt-1.5 text-[12px] text-danger">{replay?.error ?? "Replay is starting…"}</p>
      )}
    </div>
  );
}
