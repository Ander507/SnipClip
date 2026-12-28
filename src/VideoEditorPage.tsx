import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { VideoEditorModal } from "./components/VideoEditorModal";
import {
  closeVideoEditor,
  discardRecording,
  processVideoClip,
  saveProcessedRecording,
  videoEditorReady,
  videoEditorSource,
  type VideoEditorPayload,
} from "./lib/api";
import { useThemeSync } from "./lib/themeSync";

export function VideoEditorPage() {
  const [session, setSession] = useState<VideoEditorPayload | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [source, setSource] = useState<string | null>(null);
  useThemeSync();

  // GIFs are played from a video copy, which takes a moment to make
  const filePath = session?.filePath;
  useEffect(() => {
    setSource(null);
    if (!filePath) return;
    let current = true;
    void videoEditorSource(filePath)
      .then((path) => current && setSource(path))
      .catch((err) => current && setError(String(err)));
    return () => {
      current = false;
    };
  }, [filePath]);

  useEffect(() => {
    document.documentElement.classList.add("video-editor-mode");
    document.body.classList.add("video-editor-mode");

    let unlisten: (() => void) | undefined;
    let disposed = false;

    void videoEditorReady()
      .then((pending) => {
        if (pending) setSession(pending);
      })
      .catch(console.error);

    void listen<VideoEditorPayload>("video-editor-open", (event) => {
      setError(null);
      setBusy(false);
      setSession(event.payload);
    }).then((u) => {
      if (disposed) u();
      else unlisten = u;
    });

    return () => {
      disposed = true;
      unlisten?.();
      document.documentElement.classList.remove("video-editor-mode");
      document.body.classList.remove("video-editor-mode");
    };
  }, []);

  async function handleSave(opts: {
    outputFormat: "mp4" | "gif";
    startSec: number;
    endSec: number;
    crop: { x: number; y: number; width: number; height: number } | null;
    muteAudio: boolean;
    unchanged: boolean;
  }) {
    if (!session) return;
    setBusy(true);
    setError(null);
    try {
      const outPath = opts.unchanged
        ? session.filePath
        : await processVideoClip({
            inputPath: session.filePath,
            outputFormat: opts.outputFormat,
            startSec: opts.startSec,
            endSec: opts.endSec,
            crop: opts.crop,
            muteAudio: opts.muteAudio,
          });
      const cropW = opts.crop?.width ?? session.width;
      const cropH = opts.crop?.height ?? session.height;
      await saveProcessedRecording({
        filePath: outPath,
        outputFormat: opts.outputFormat,
        width: cropW,
        height: cropH,
        vaultId: session.vaultId ?? null,
        discardInput: session.isDraft ? session.filePath : null,
      });
      setSession(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleDiscard() {
    if (!session) return;
    setBusy(true);
    try {
      await discardRecording(session.filePath, session.vaultId ?? null);
      setSession(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleClose() {
    // the recording is already in the library, so closing never loses anything
    if (busy) return;
    await closeVideoEditor();
    setSession(null);
  }

  if (!session) {
    return <div className="h-full w-full bg-app" />;
  }

  return (
    <VideoEditorModal
      key={session.filePath}
      session={session}
      source={source}
      busy={busy}
      error={error}
      onSave={handleSave}
      onDiscard={handleDiscard}
      onClose={handleClose}
    />
  );
}
