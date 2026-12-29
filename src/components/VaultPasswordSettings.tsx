import { useEffect, useState, type FormEvent } from "react";
import { Lock, Unlock } from "lucide-react";
import { setVaultPassword, vaultStatus, type VaultStatus } from "../lib/api";

const BUTTON =
  "inline-flex items-center gap-1.5 rounded-md border border-line bg-hover px-3 py-2 text-[12px] font-medium text-fg-secondary transition hover:bg-muted disabled:opacity-50";
const INPUT =
  "w-full rounded-md border border-line bg-inset px-3 py-2 text-[13px] text-fg outline-none focus:border-accent disabled:opacity-50";

export function VaultPasswordSettings() {
  const [status, setStatus] = useState<VaultStatus | null>(null);
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    vaultStatus()
      .then(setStatus)
      .catch((err) => setError(String(err)));
  }, []);

  const mismatch = repeat !== "" && !password.startsWith(repeat);

  async function apply(next: string, message: string) {
    if (busy) return;
    setBusy(true);
    setDone(null);
    setError(null);
    try {
      setStatus(await setVaultPassword(next));
      setPassword("");
      setRepeat("");
      setDone(message);
    } catch (err) {
      setError(String(err));
      // The change can succeed and still end in a warning.
      await vaultStatus().then(setStatus).catch(() => undefined);
    } finally {
      setBusy(false);
      setConfirmRemove(false);
    }
  }

  function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!password) return;
    if (password !== repeat) {
      setDone(null);
      setError("The two passwords are not the same.");
      return;
    }
    void apply(
      password,
      status?.protected
        ? "Password changed. Your library is encrypted with the new password."
        : "Password set. Your library is now encrypted, and SnipClip asks for the password when it starts."
    );
  }

  const isProtected = Boolean(status?.protected);

  return (
    <>
      <div>
        <h3 className="flex items-center gap-2 text-[11px] font-semibold uppercase tracking-wider text-fg-muted">
          <Lock size={11} /> Vault password
        </h3>
        <p className="mt-1 text-[12px] text-fg-muted">
          Encrypts your clips, screenshots and settings on disk. SnipClip asks for the password when
          it starts and saves nothing until you enter it. Recordings are separate video files and
          are not encrypted. If you forget the password, your library cannot be recovered.
        </p>
      </div>
      <div className="space-y-3 rounded-lg border border-line bg-raised px-4 py-3 text-[12px] text-fg-secondary">
        {status?.inactivePassword && (
          <p className="text-danger">
            The password you set earlier is not protecting your library. Set it again to encrypt
            your clips, or remove it.
          </p>
        )}
        {isProtected && <p>Your library is encrypted.</p>}

        <form onSubmit={handleSubmit} className="space-y-2">
          <label htmlFor="vault-password" className="block">
            New password
          </label>
          <input
            id="vault-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            disabled={busy}
            className={INPUT}
          />
          <label htmlFor="vault-password-repeat" className="block">
            Repeat new password
          </label>
          <input
            id="vault-password-repeat"
            type="password"
            autoComplete="new-password"
            value={repeat}
            onChange={(e) => setRepeat(e.target.value)}
            disabled={busy}
            aria-invalid={mismatch}
            className={INPUT}
          />
          {mismatch && <p className="text-danger">The two passwords are not the same.</p>}
          <button
            type="submit"
            disabled={busy || !status || !password || !repeat}
            className="inline-flex items-center gap-1.5 rounded-md bg-accent px-3 py-2 text-[12px] font-semibold text-accent-fg hover:brightness-110 disabled:opacity-50"
          >
            <Lock size={12} />
            {busy ? "Working…" : isProtected ? "Change password" : "Set password"}
          </button>
        </form>

        {(isProtected || status?.inactivePassword) &&
          (confirmRemove ? (
            <div className="space-y-2">
              <p>Without a password, anyone who can open your files can read your clips.</p>
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  className={BUTTON}
                  disabled={busy}
                  onClick={() => void apply("", "Password removed. Your library is not encrypted.")}
                >
                  <Unlock size={12} /> Remove password
                </button>
                <button
                  type="button"
                  className={BUTTON}
                  disabled={busy}
                  onClick={() => setConfirmRemove(false)}
                >
                  Cancel
                </button>
              </div>
            </div>
          ) : (
            <button
              type="button"
              className={BUTTON}
              disabled={busy}
              onClick={() => setConfirmRemove(true)}
            >
              <Unlock size={12} /> Remove password…
            </button>
          ))}

        {isProtected && status?.readableBackups && (
          <p className="break-words text-fg-muted">
            Older copies of your library in {status.readableBackups} are not encrypted. Delete them
            when you no longer need them.
          </p>
        )}
        {done && (
          <p role="status" className="text-fg-muted">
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
