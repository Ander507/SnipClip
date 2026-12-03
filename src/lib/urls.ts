/** Strip trailing punctuation often glued to URLs in prose or markdown. */
function stripTrailingUrlPunctuation(raw: string): string {
  let s = raw;
  const trailing = /[.,;:!?)}\]'"]+$/;
  while (trailing.test(s)) {
    s = s.replace(trailing, "");
  }
  return s;
}

/** Pull the first http(s) or www URL out of clipboard text. */
function extractUrlCandidate(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed) return null;

  const markdown = trimmed.match(/\[[^\]]*\]\((https?:\/\/[^)\s]+|www\.[^)\s]+)\)/i);
  if (markdown?.[1]) return stripTrailingUrlPunctuation(markdown[1]);

  const http = trimmed.match(/https?:\/\/[^\s<>"']+/i);
  if (http?.[0]) return stripTrailingUrlPunctuation(http[0]);

  const www = trimmed.match(/www\.[^\s<>"']+/i);
  if (www?.[0]) return stripTrailingUrlPunctuation(www[0]);

  return null;
}

/** One line that is nothing but a URL (no spaces, no surrounding prose). */
const URL_LINE_RE = /^(?:https?:\/\/|www\.)[^\s<>"'`]+$/i;
/** "A few short lines" of URLs still counts as a link item. */
const MAX_URL_LINES = 5;
const MAX_URL_LINE_CHARS = 2048;

/**
 * True only when the WHOLE clipboard text is one URL, or at most a few short lines that are
 * all URLs. A paragraph (or checklist, code, ...) that merely contains a URL is not a link.
 */
export function isUrlOnlyText(text: string | null | undefined): boolean {
  if (!text) return false;
  const lines = text
    .trim()
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
  if (lines.length === 0 || lines.length > MAX_URL_LINES) return false;
  return lines.every((l) => l.length <= MAX_URL_LINE_CHARS && URL_LINE_RE.test(l));
}

/** Normalize clipboard text into a browser-ready href, or null if it isn't a link. */
export function linkHrefFromText(text: string): string | null {
  const candidate = extractUrlCandidate(text);
  if (!candidate) return null;

  const href = candidate.startsWith("www.")
    ? `https://${candidate}`
    : candidate;

  try {
    return new URL(href).href;
  } catch {
    return null;
  }
}

/**
 * Decided by the content, not the stored type: older rows were stored as "link" for any text
 * that merely started with a URL, so a stored "link" is only trusted when the text is a URL.
 */
export function isLinkItem(contentType: string, content: string): boolean {
  if (contentType !== "text" && contentType !== "link") return false;
  return isUrlOnlyText(content) && linkHrefFromText(content) != null;
}

export function displayUrl(text: string): string {
  const href = linkHrefFromText(text);
  if (href) {
    try {
      const u = new URL(href);
      const path = u.pathname === "/" ? "" : u.pathname;
      const extra = text.trim().split(/\r?\n/).filter((l) => l.trim()).length - 1;
      return u.hostname + path + (extra > 0 ? ` (+${extra} more)` : "");
    } catch {
      return text.trim().slice(0, 120);
    }
  }
  return text.trim().slice(0, 120);
}
