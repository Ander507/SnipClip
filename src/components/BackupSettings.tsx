import { useEffect, useRef, useState, type FormEvent } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import { relaunch } from "@tauri-apps/plugin-process";
import { Download, RotateCcw } from "lucide-react";
import {
  cancelVaultImport,
  confirmVaultImport,
  exportVault,
  prepareVaultImport,
  type BackupSummary,
} from "../lib/api";

type Restore =
  | { step: "password"; path: string }
  | { step: "confirm"; summary: BackupSummary }
  | { step: "restart" };

const BUTTON =
  "inline-flex items-center gap-1.5 rounded-md border border-line bg-hover px-3 py-2 text-[12px] font-medium text-fg-secondary transition hover:bg-muted disabled:opacity-50";

const clips = (n: number) => `${n.toLocaleString()} ${n === 1 ? "clip" : "clips"}`;

export function BackupSettings() {
  const [busy, setBusy] = useState<"backup" | "check" | null>(null);
  const [restore, setRestore] = useState<Restore | null>(null);
  const [password, setPassword] = useState("");
  const [done, setDone] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Leaving Settings before confirming drops the prepared copy.
  const unconfirmed = useRef(false);
  unconfirmed.current = restore?.step === "confirm";
  useEffect(
    () => () => {
      if (unconfirmed.current) void cancelVaultImport().catch(() => undefined);
    },
    []
  );

  async function run(kind: "backup" | "check", work: () => Promise<void>) {
    if (busy) return;
    setBusy(kind);
    setError(null);
    setDone(null);
    try {
      await work();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  }

  const handleBackup = () =>
    run("backup", async () => {
      const path = await save({
        defaultPath: `snipclip-backup-${new Date().toISOString().slice(0, 10)}.db`,
        filters: [{ name: "SnipClip backup", extensions: ["db"] }],
      });
      if (!path) return;
      const summary = await exportVault(path);
      setDone(
        `Backed up ${clips(summary.items)} to ${path}.` +
          (summary.encrypted ? " You need your vault password to restore it." : "")
      );
    });

  async function check(path: string, pw?: string) {
    const summary = await prepareVaultImport(path, pw);
    setPassword("");
    setRestore(summary.needsPassword ? { step: "password", path } : { step: "confirm", summary });
  }

  const handleChoose = () =>
    run("check", async () => {
      const path = await open({
        multiple: false,
        filters: [{ name: "SnipClip backup", extensions: ["db", "enc"] }],
      });
      if (typeof path === "string") await check(path);
    });

  function handlePassword(event: FormEvent) {
    event.preventDefault();
    if (restore?.step === "password" && password) {
      void run("check", () => check(restore.path, password));
    }
  }

  const handleConfirm = () =>
    run("check", async () => {
      await confirmVaultImport();
      setRestore({ step: "restart" });
    });

  async function handleCancel() {
    setRestore(null);
    setPassword("");
    setError(null);
    await cancelVaultImport().catch(() => undefined);
  }

  return (
    <>
      <div>
        <h3 className="flex items-center gap-2 text-[11px] font-semibold uppercase tracking-wider text-fg-muted">
          <Download size={11} /> Backup and restore
        </h3>
        <p className="mt-1 text-[12px] text-fg-muted">
          Saves your clips, screenshots and settings to one file. Recordings stay in your Videos
          folder and are not included.
        </p>
      </div>
      <div className="space-y-3 rounded-lg border border-line bg-raised px-4 py-3 text-[12px] text-fg-secondary">
        {!restore && (
          <div className="flex flex-wrap gap-2">
            <button type="button" className={BUTTON} disabled={!!busy} onClick={() => void handleBackup()}>
              <Download size={12} /> {busy === "backup" ? "Backing up…" : "Back up…"}
            </button>
            <button type="button" className={BUTTON} disabled={!!busy} onClick={() => void handleChoose()}>
              <RotateCcw size={12} /> {busy === "check" ? "Checking…" : "Restore…"}
            </button>
          </div>
        )}

        {restore?.step === "password" && (
          <form onSubmit={handlePassword} className="space-y-2">
            <label htmlFor="backup-password" className="block">
              This file is encrypted or is not a SnipClip backup. Enter the vault password it was
              made with.
            </label>
            <input
              id="backup-password"
              type="password"
              autoFocus
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              className="w-full rounded-md border border-line bg-app px-3 py-2 text-[12px] text-fg"
            />
            <div className="flex flex-wrap gap-2">
              <button type="submit" className={BUTTON} disabled={!!busy || !password}>
                {busy ? "Checking…" : "Check backup"}
              </button>
              <button type="button" className={BUTTON} disabled={!!busy} onClick={() => void handleCancel()}>
                Cancel
              </button>
            </div>
          </form>
        )}

        {restore?.step === "confirm" && (
          <div className="space-y-2">
            <p>
              This backup has {clips(restore.summary.items)} ({restore.summary.pinned.toLocaleString()}{" "}
              pinned). It will replace your current clips, settings and vault password. Your current
              library is moved to a backups folder, not deleted.
            </p>
            <div className="flex flex-wrap gap-2">
              <button type="button" className={BUTTON} disabled={!!busy} onClick={() => void handleConfirm()}>
                <RotateCcw size={12} /> Replace my library
              </button>
              <button type="button" className={BUTTON} disabled={!!busy} onClick={() => void handleCancel()}>
                Cancel
              </button>
            </div>
          </div>
        )}

        {restore?.step === "restart" && (
          <div className="space-y-2">
            <p>
              The backup will be restored the next time SnipClip starts. Anything you copy before
              then stays in the old library.
            </p>
            <button
              type="button"
              className={BUTTON}
              onClick={() => void relaunch().catch((err) => setError(String(err)))}
            >
              <RotateCcw size={12} /> Restart now
            </button>
          </div>
        )}

        {done && (
          <p role="status" className="break-words text-fg-muted">
            {done}
          </p>
        )}
        {error && (
          <p role="alert" className="break-words text-danger">
            {error}
          </p>
        )}
      </div>
    </>
  );
}
