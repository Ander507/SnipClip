import { useCallback, useEffect, useRef, useState } from "react";
import { useModal } from "../lib/useModal";
import { Download } from "lucide-react";
import { cancelFfmpegDownload, ffmpegStatus, installFfmpeg, type FfmpegStatus } from "../lib/api";

const megabytes = (bytes: number) => Math.round(bytes / 1_000_000);

function useFfmpeg() {
  const [info, setInfo] = useState<FfmpegStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  const alive = useRef(true);

  const refresh = useCallback(async () => {
    const next = await ffmpegStatus().catch(() => null);
    if (alive.current && next) setInfo(next);
  }, []);

  useEffect(() => {
    alive.current = true;
    void refresh();
    return () => {
      alive.current = false;
    };
  }, [refresh]);

  // The download may have been started from another place, so progress is always asked for
  const busy = starting || info?.received != null;
  useEffect(() => {
    if (!busy) return;
    const timer = setInterval(() => void refresh(), 250);
    return () => clearInterval(timer);
  }, [busy, refresh]);

  const install = useCallback(async () => {
    setStarting(true);
    setError(null);
    try {
      await installFfmpeg();
    } catch (err) {
      if (alive.current && !String(err).includes("cancelled")) setError(String(err));
    }
    await refresh();
    if (alive.current) setStarting(false);
  }, [refresh]);

  return { info, error, busy, install };
}

function Progress({ info }: { info: FfmpegStatus }) {
  const received = info.received ?? 0;
  const done = received >= info.bytes;
  return (
    <div className="mt-3">
      <div
        role="progressbar"
        aria-label="ffmpeg download"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round((received / info.bytes) * 100)}
        className="h-1.5 overflow-hidden rounded-full bg-inset"
      >
        <div
          className="h-full rounded-full bg-accent"
          style={{ width: `${Math.min(100, (received / info.bytes) * 100)}%` }}
        />
      </div>
      <p className="mt-1.5 text-[11px] tabular-nums text-fg-muted">
        {done ? "Checking and unpacking…" : `${megabytes(received)} of ${megabytes(info.bytes)} MB`}
      </p>
    </div>
  );
}

/** Asked the first time something needs ffmpeg. */
export function VideoToolsDialog({ recordKey, onClose }: { recordKey: string; onClose: () => void }) {
  const { info, error, busy, install } = useFfmpeg();
  const boxRef = useRef<HTMLDivElement>(null);
  useModal(boxRef, info != null);
  const ready = info?.path != null;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || busy) return;
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [busy, onClose]);

  if (!info) return null;
  return (
    <div className="fixed inset-0 z-[900] flex items-center justify-center bg-black/60 p-6 select-none">
      <div
        ref={boxRef}
        role="dialog"
        tabIndex={-1}
        aria-modal="true"
        aria-labelledby="video-tools-title"
        className="w-full max-w-sm rounded-xl border border-line-strong bg-raised p-5 shadow-2xl"
      >
        <h2 id="video-tools-title" className="text-[14px] font-semibold text-fg">
          {ready ? "Ready to record" : "Recording needs ffmpeg"}
        </h2>
        <p className="mt-1.5 text-[12px] leading-relaxed text-fg-muted">
          {ready
            ? `Press ${recordKey} to record your screen.`
            : `ffmpeg is a free, open-source video program. SnipClip downloads version ${info.version} (${megabytes(
                info.bytes
              )} MB) from GitHub once, and checks that the file is genuine before using it.`}
        </p>
        {busy && !ready && <Progress info={info} />}
        {error && (
          <p role="alert" className="mt-3 text-[12px] text-danger">
            {error}
          </p>
        )}
        <div className="mt-4 flex justify-end gap-2">
          {!ready && (
            <button
              type="button"
              onClick={busy ? () => void cancelFfmpegDownload() : onClose}
              className="rounded-md px-3 py-1.5 text-[12px] text-fg-muted hover:bg-hover hover:text-fg"
            >
              {busy ? "Cancel" : "Not now"}
            </button>
          )}
          <button
            type="button"
            autoFocus
            disabled={busy && !ready}
            onClick={ready ? onClose : () => void install()}
            className="rounded-md bg-accent px-3.5 py-1.5 text-[12px] font-semibold text-accent-fg hover:brightness-110 disabled:opacity-50"
          >
            {ready ? "Done" : busy ? "Downloading…" : error ? "Try again" : "Download"}
          </button>
        </div>
      </div>
    </div>
  );
}

/** The same in Settings. `onlyMissing` hides it once there is nothing to do. */
export function VideoToolsRow({ onlyMissing = false }: { onlyMissing?: boolean }) {
  const { info, error, busy, install } = useFfmpeg();
  if (!info || (info.path && onlyMissing)) return null;
  return (
    <div className="rounded-lg border border-line bg-raised px-4 py-3">
      <div className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <span className="block text-[13px] text-fg-secondary">ffmpeg</span>
          <span className="block truncate text-[11px] text-fg-muted" title={info.path ?? undefined}>
            {info.own
              ? `Installed, version ${info.version}`
              : info.path
                ? `Uses the one on your PC: ${info.path}`
                : `Needed for recording and replay. ${megabytes(info.bytes)} MB from GitHub.`}
          </span>
        </div>
        {!info.path && info.canInstall && (
          <button
            type="button"
            onClick={busy ? () => void cancelFfmpegDownload() : () => void install()}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-line bg-hover px-3 py-2 text-[12px] font-medium text-fg-secondary transition hover:bg-muted"
          >
            {!busy && <Download size={13} />}
            {busy ? "Cancel" : "Download"}
          </button>
        )}
      </div>
      {busy && !info.path && <Progress info={info} />}
      {error && (
        <p role="alert" className="mt-2 text-[12px] text-danger">
          {error}
        </p>
      )}
    </div>
  );
}
