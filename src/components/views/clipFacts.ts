import type { ClipboardItem } from "../../lib/types";
import { detectLanguage, isCodeLanguage, languageLabel, type DetectedLanguage } from "../../lib/codeDetect";
import { charCountLabel, dimensionsLabel } from "../../lib/itemMeta";
import { parseMathContent } from "../../lib/mathContent";
import { parseTranslatedContent } from "../../lib/translatedContent";
import { displayUrl, isLinkItem, linkHrefFromText } from "../../lib/urls";
import { isImageItem, isVideoItem, videoFileName, videoKindLabel } from "../itemParts";

/** Everything the views need to know about a clip, worked out in one place. */
export interface ClipFacts {
  kind: "text" | "code" | "link" | "math" | "translated" | "image" | "video";
  /** Name of the kind, for people. */
  kindLabel: string;
  /** One line that says what this is. */
  title: string;
  /** Text to show, if the clip has any. */
  body: string;
  href: string | null;
  size: string | null;
  mathResult: string | null;
  original: string | null;
}

/** What a caller may do with a clip. */
export interface ClipActions {
  select: (id: number) => void;
  /** What Enter does: paste into the last app, or copy. */
  primary: (id: number) => void;
  copy: (id: number) => void;
  copyOriginal: (id: number) => void;
  copyMathResult: (id: number) => void;
  extractText: (id: number) => void;
  pin: (id: number) => void;
  remove: (id: number) => void;
  open: (id: number) => void;
  editVideo: (id: number) => void;
  openLink: (url: string) => void;
  update: (id: number, content: string) => void;
}

const firstLine = (text: string) => text.slice(0, 400).trim().split("\n")[0].trim();

export function clipFacts(item: ClipboardItem): ClipFacts {
  const text = item.content || item.preview || "";
  const base = { href: null, mathResult: null, original: null };
  const chars =
    item.contentTruncated && item.contentLength
      ? `${item.contentLength.toLocaleString()} characters`
      : charCountLabel(text)?.replace("char", "character") ?? null;

  if (isImageItem(item)) {
    const kindLabel = item.contentType === "screenshot" ? "Screenshot" : "Image";
    const named = item.preview && !item.preview.startsWith("data:") ? item.preview : kindLabel;
    return { ...base, kind: "image", kindLabel, title: named, body: "", size: dimensionsLabel(item) };
  }
  if (isVideoItem(item)) {
    return {
      ...base,
      kind: "video",
      kindLabel: videoKindLabel(item),
      title: videoFileName(item) || videoKindLabel(item),
      body: "",
      size: dimensionsLabel(item),
    };
  }
  if (item.contentType === "math") {
    const { expression, result } = parseMathContent(item.content || "", item.preview || "");
    return {
      ...base,
      kind: "math",
      kindLabel: "Calculation",
      title: result ? `${expression} = ${result}` : expression || "Calculation",
      body: expression,
      mathResult: result || null,
      size: null,
    };
  }
  if (item.contentType === "translated") {
    const { translated, original } = parseTranslatedContent(text);
    return {
      ...base,
      kind: "translated",
      kindLabel: "Translation",
      title: firstLine(translated) || "Translation",
      body: translated,
      original: original || null,
      size: chars,
    };
  }
  const lang: DetectedLanguage = item.contentType === "text" ? detectLanguage(text) : "plain";
  if (isCodeLanguage(lang)) {
    return { ...base, kind: "code", kindLabel: languageLabel(lang), title: firstLine(text), body: text, size: chars };
  }
  if (isLinkItem(item.contentType, text)) {
    return {
      ...base,
      kind: "link",
      kindLabel: "Link",
      title: displayUrl(text),
      body: text,
      href: linkHrefFromText(text),
      size: null,
    };
  }
  return { ...base, kind: "text", kindLabel: "Text", title: firstLine(text) || "Empty text", body: text, size: chars };
}

/** Text that can be changed in place. Calculations and translations are made by SnipClip. */
export const canEditText = (facts: ClipFacts) =>
  facts.kind === "text" || facts.kind === "code" || facts.kind === "link";
