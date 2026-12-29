import React, { Suspense, lazy } from "react";
import ReactDOM from "react-dom/client";
import "./index.css";
import { invoke } from "@tauri-apps/api/core";
import { ErrorScreen, type OverlayClose } from "./components/ErrorScreen";
import { applyCachedTheme } from "./lib/themeSync";

// Every Tauri window loads this same entry, so static imports made the snip overlay and the
// recorder bar parse the entire main app before they could draw. Splitting per window means
// each one only downloads its own chunk.
const App = lazy(() => import("./App"));
const SnipPage = lazy(() => import("./SnipPage").then((m) => ({ default: m.SnipPage })));
const RecorderBarPage = lazy(() =>
  import("./RecorderBarPage").then((m) => ({ default: m.RecorderBarPage }))
);
const CommandPalette = lazy(() =>
  import("./CommandPalettePage").then((m) => ({ default: m.CommandPalette }))
);
const ScreenshotPopup = lazy(() =>
  import("./ScreenshotPopupPage").then((m) => ({ default: m.ScreenshotPopup }))
);
const ReplayToastPage = lazy(() =>
  import("./ReplayToastPage").then((m) => ({ default: m.ReplayToastPage }))
);
const VideoEditorPage = lazy(() =>
  import("./VideoEditorPage").then((m) => ({ default: m.VideoEditorPage }))
);

const params = new URLSearchParams(window.location.search);
const isSnipMode = params.get("mode") === "snip";
// isolating the react popup component via url flags so the secondary window doesn't crash trying to load the full app
const isPopupView = params.get("view") === "popup";
const isRecorderView = params.get("view") === "recorder";
const isPaletteView = params.get("view") === "palette";
const isVideoEditorView = params.get("view") === "video-editor";
const isReplayToastView = params.get("view") === "replay-toast";

if (isSnipMode) {
  document.documentElement.classList.add("snip-mode");
  document.body.classList.add("snip-mode");
}

if (isPopupView || isRecorderView || isPaletteView || isReplayToastView) {
  document.documentElement.classList.add("popup-mode");
  document.body.classList.add("popup-mode");
  const root = document.getElementById("root");
  document.documentElement.style.backgroundColor = "transparent";
  document.body.style.backgroundColor = "transparent";
  if (root) root.style.backgroundColor = "transparent";
}

if (isPaletteView) {
  document.documentElement.classList.add("palette-mode");
  document.body.classList.add("palette-mode");
}

if (isRecorderView) {
  document.documentElement.classList.add("recorder-mode");
  document.body.classList.add("recorder-mode");
}

if (isVideoEditorView) {
  document.documentElement.classList.add("video-editor-mode");
  document.body.classList.add("video-editor-mode");
}

// Paint the last saved theme before React mounts; each window confirms it once IPC answers.
applyCachedTheme({
  effects: !(isPopupView || isRecorderView || isPaletteView || isReplayToastView),
});

// Disable the WebView / Edge right-click menu in the desktop shell
document.addEventListener("contextmenu", (e) => e.preventDefault());

const overlay: OverlayClose | undefined = isSnipMode
  ? { command: "close_snipper", args: { restoreMain: false } }
  : isPopupView
    ? { command: "close_screenshot_popup" }
    : isPaletteView
      ? { command: "hide_command_palette" }
      : isRecorderView || isReplayToastView
        ? null
        : undefined;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorScreen
      overlay={overlay}
      close={isVideoEditorView ? () => invoke("close_video_editor") : undefined}
      onError={isVideoEditorView || overlay !== undefined ? undefined : () => invoke("library_drawn")}
    >
      {/* null fallback keeps the transparent overlay windows from flashing a background */}
      <Suspense fallback={null}>
        {isReplayToastView ? (
          <ReplayToastPage />
        ) : isPopupView ? (
          <ScreenshotPopup />
        ) : isPaletteView ? (
          <CommandPalette />
        ) : isRecorderView ? (
          <RecorderBarPage />
        ) : isVideoEditorView ? (
          <VideoEditorPage />
        ) : isSnipMode ? (
          <SnipPage />
        ) : (
          <App />
        )}
      </Suspense>
    </ErrorScreen>
  </React.StrictMode>
);
