import { Component, type ErrorInfo, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

const RELOADED_AT = "snipclip.reloadedAfterError";
const WAIT_BETWEEN_RELOADS = 10_000;

/** Overlays have no room for a message, and a broken one could cover the screen with nothing. */
export type OverlayClose = { command: string; args?: Record<string, unknown> } | null;

type Props = {
  children: ReactNode;
  /** Set for overlays: how to put it away. `null` when there is nothing to close. */
  overlay?: OverlayClose;
  close?: () => Promise<unknown>;
  onError?: () => Promise<unknown>;
};

/** Catches what would otherwise leave the window blank until SnipClip is restarted. */
export class ErrorScreen extends Component<Props, { error: unknown; failed: boolean }> {
  state = { error: null as unknown, failed: false };

  static getDerivedStateFromError(error: unknown) {
    return { error, failed: true };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    console.error(error, info.componentStack);
    const { overlay, onError } = this.props;
    if (onError) void onError().catch(console.error);
    if (overlay === undefined) return;
    if (overlay) void invoke(overlay.command, overlay.args).catch(console.error);
    // at once the first time, then slowly, so a lasting fault does not keep the computer busy
    const last = Number(sessionStorage.getItem(RELOADED_AT) ?? 0);
    const wait = Date.now() - last < WAIT_BETWEEN_RELOADS ? WAIT_BETWEEN_RELOADS : 0;
    window.setTimeout(() => {
      sessionStorage.setItem(RELOADED_AT, String(Date.now()));
      window.location.reload();
    }, wait);
  }

  render() {
    const { failed, error } = this.state;
    if (!failed) return this.props.children;
    if (this.props.overlay !== undefined) return null;
    const close = this.props.close ?? (() => getCurrentWindow().close());
    return (
      <div
        role="alert"
        data-tauri-drag-region
        className="flex h-screen flex-col items-center justify-center bg-app px-8 text-center text-fg select-none"
      >
        <h1 className="text-[15px] font-semibold">This window ran into a problem</h1>
        <p className="mt-2 max-w-sm text-[13px] text-fg-secondary">
          Your saved clips are not affected. Reload the window to carry on.
        </p>
        <div className="mt-5 flex gap-2">
          <button
            type="button"
            autoFocus
            onClick={() => window.location.reload()}
            className="rounded-md bg-accent px-3.5 py-1.5 text-[12px] font-semibold text-accent-fg hover:brightness-110"
          >
            Reload
          </button>
          <button
            type="button"
            onClick={() => void close().catch(console.error)}
            className="rounded-md border border-line px-3.5 py-1.5 text-[12px] text-fg-secondary hover:bg-hover"
          >
            Close
          </button>
        </div>
        <details className="mt-6 max-w-lg text-[11px] text-fg-muted">
          <summary className="cursor-pointer">What went wrong</summary>
          <pre className="mt-2 max-h-40 overflow-auto text-left whitespace-pre-wrap select-text">
            {error instanceof Error ? `${error.name}: ${error.message}` : String(error)}
          </pre>
        </details>
      </div>
    );
  }
}
