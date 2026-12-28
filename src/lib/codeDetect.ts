/**
 * Lightweight, deterministic content labelling for clipboard text.
 *
 * Priority (first match wins):
 *   1. URLs (handled by urls.ts; a URL-only text is never code)
 *   2. JSON / HTML / XML / terminal output / shell commands (reliably identifiable shapes)
 *   3. Markdown (checklists, headings, lists, fenced code, tables)
 *   4. Programming languages, only with several independent signals scaled to the length
 *   5. Plain text
 *
 * When unsure the answer is "plain". A language is never guessed from a single keyword.
 */
import { isUrlOnlyText } from "./urls.ts";

export type DetectedLanguage =
  | "rust"
  | "csharp"
  | "java"
  | "typescript"
  | "javascript"
  | "python"
  | "html"
  | "css"
  | "json"
  | "sql"
  | "go"
  | "shell"
  | "markdown"
  | "code"
  | "plain";

/** Text past this point is ignored by the heuristics (keeps detection cheap on huge copies). */
const MAX_ANALYZED_CHARS = 12_000;
const CACHE_LIMIT = 400;
const cache = new Map<string, DetectedLanguage>();

type Sig = readonly [RegExp, number, number?];

/** Weighted sum of regex hits; each signal contributes at most `cap` (default 2) times. */
function score(text: string, sigs: readonly Sig[]): number {
  let total = 0;
  for (const [re, weight, cap = 2] of sigs) {
    const m = text.match(re);
    if (m) total += weight * Math.min(m.length, cap);
  }
  return total;
}

// ---------------------------------------------------------------------------------------
// Fenced code blocks
// ---------------------------------------------------------------------------------------

const FENCE_LINE_RE = /^[ \t]*(?:```|~~~)/;

const FENCE_LANGS: Record<string, DetectedLanguage> = {
  rs: "rust",
  rust: "rust",
  cs: "csharp",
  csharp: "csharp",
  ts: "typescript",
  tsx: "typescript",
  typescript: "typescript",
  js: "javascript",
  jsx: "javascript",
  javascript: "javascript",
  py: "python",
  python: "python",
  html: "html",
  xml: "html",
  css: "css",
  scss: "css",
  json: "json",
  sql: "sql",
  go: "go",
  golang: "go",
  java: "java",
  bash: "shell",
  sh: "shell",
  shell: "shell",
  zsh: "shell",
  powershell: "shell",
  ps1: "shell",
  cmd: "shell",
  bat: "shell",
  md: "markdown",
  markdown: "markdown",
};

/**
 * A whole text that is ONE fenced block keeps the fence's language (the preview strips the
 * fences). Fences mixed with other content are Markdown and are handled by `detectMarkdown`.
 */
function detectLoneFence(trimmed: string): DetectedLanguage | null {
  const lines = trimmed.split(/\r?\n/);
  const first = lines[0] ?? "";
  if (!FENCE_LINE_RE.test(first)) return null;

  let fenceLines = 0;
  for (const l of lines) if (FENCE_LINE_RE.test(l)) fenceLines++;
  const closed = fenceLines === 2 && FENCE_LINE_RE.test(lines[lines.length - 1] ?? "");
  if (fenceLines !== 1 && !closed) return null;

  const info = first.trim().replace(/^(?:```|~~~)/, "").trim();
  const tag = info.split(/[\s{]/)[0]?.toLowerCase() ?? "";
  if (tag) return FENCE_LANGS[tag] ?? "code";

  // Bare fence: judge the inside, fall back to generic code.
  const inner = lines.slice(1, closed ? -1 : undefined).join("\n").trim();
  if (inner.length < 6) return "code";
  const guess = detectBody(inner);
  return guess === "plain" || guess === "markdown" ? "code" : guess;
}

// ---------------------------------------------------------------------------------------
// Structured formats
// ---------------------------------------------------------------------------------------

function looksJson(t: string): boolean {
  const first = t[0];
  const last = t[t.length - 1];
  if (!((first === "{" && last === "}") || (first === "[" && last === "]"))) return false;
  try {
    const v: unknown = JSON.parse(t);
    return typeof v === "object" && v !== null;
  } catch {
    return false;
  }
}

function looksMarkup(t: string): boolean {
  if (/^<!doctype\s+html/i.test(t) || /^<\?xml\s/i.test(t)) return true;
  if (!t.startsWith("<") || !t.endsWith(">")) return false;
  const tags = t.match(/<\/?[A-Za-z][\w:-]*(?:\s[^<>]*)?\/?>/g);
  if (!tags || tags.length < 2) return false;
  return /<\/[A-Za-z]/.test(t) || /\/>/.test(t);
}

/** Compiler / package-manager / PowerShell transcripts. */
function looksTerminalOutput(text: string): boolean {
  return (
    /error\[E\d+\]:|could not compile|rustc --explain|^[ \t]*-->\s+\S+\.\w+:\d+/m.test(text) ||
    /npm error|npm ERR!|Missing script:|^PS [A-Za-z]:\\|CategoryInfo\s*:|FullyQualifiedErrorId/m.test(
      text
    )
  );
}

const RUST_HINT_RE =
  /\bfn\s+\w+|\blet\s+mut\b|println!|#\[derive|\bpub\s+fn\b|\bimpl\s+\w+|\buse\s+\w+::|error\[E\d+\]:/;

// ---------------------------------------------------------------------------------------
// Shell commands
// ---------------------------------------------------------------------------------------

const SHELL_TOOLS =
  "git|npm|npx|pnpm|yarn|bun|node|deno|cargo|rustup|rustc|go|dotnet|python3?|py|pip3?|docker|" +
  "docker-compose|kubectl|helm|terraform|aws|az|gcloud|gh|curl|wget|ssh|scp|rsync|sudo|apt|" +
  "apt-get|brew|choco|winget|scoop|make|cmake|cd|ls|dir|cat|echo|grep|find|sed|awk|chmod|" +
  "chown|mkdir|rm|cp|mv|touch|tar|unzip|export|source|tauri|vite|tsc|Get-\\w+|Set-\\w+|" +
  "New-\\w+|Remove-\\w+|Write-\\w+|Invoke-\\w+|Start-\\w+|Stop-\\w+|Import-\\w+|Test-\\w+";

const SHELL_LINE_RE = new RegExp(
  "^(?:\\$[ \\t]+|>[ \\t]+|PS [^>\\n]*>[ \\t]*|[A-Za-z]:\\\\[^>\\n]*>[ \\t]*)?" +
    "(?:sudo[ \\t]+)?(" +
    SHELL_TOOLS +
    ")(?:[ \\t]+(.*))?$"
);

const SHELL_SUBCOMMANDS: Record<string, RegExp> = {
  git: /^(?:commit|push|pull|clone|checkout|switch|add|status|log|diff|merge|rebase|stash|fetch|branch|reset|tag|init|remote|restore|cherry-pick|show)\b/,
  npm: /^(?:run|install|i|ci|test|start|init|publish|exec|update|uninstall|link|pack|audit|version)\b/,
  npx: /^\S/,
  pnpm: /^(?:run|install|i|add|dlx|exec|test|start|build|dev|update|remove)\b/,
  yarn: /^(?:run|install|add|build|dev|test|start|remove|upgrade|dlx)\b/,
  bun: /^(?:run|install|add|x|test|build|dev|remove)\b/,
  cargo: /^(?:build|run|test|check|add|install|clippy|fmt|new|init|bench|doc|publish|update|clean|tauri)\b/,
  docker: /^(?:run|build|compose|ps|exec|pull|push|images|stop|start|rm|rmi|logs|volume|network)\b/,
  "docker-compose": /^(?:up|down|build|ps|logs|exec|run|pull)\b/,
  kubectl: /^(?:get|apply|delete|describe|logs|exec|config|rollout|port-forward)\b/,
  go: /^(?:build|run|test|mod|get|install|fmt|vet|generate|tool)\b/,
  dotnet: /^(?:build|run|test|new|add|restore|publish|tool|ef)\b/,
  pip: /^(?:install|uninstall|freeze|list|show|download)\b/,
  pip3: /^(?:install|uninstall|freeze|list|show|download)\b/,
  gh: /^(?:pr|issue|repo|run|workflow|release|auth|api)\b/,
  brew: /^(?:install|uninstall|update|upgrade|tap|list|search)\b/,
  apt: /^(?:install|update|upgrade|remove|search)\b/,
  "apt-get": /^(?:install|update|upgrade|remove)\b/,
  winget: /^(?:install|uninstall|upgrade|search|list)\b/,
  choco: /^(?:install|uninstall|upgrade|search|list)\b/,
  scoop: /^(?:install|uninstall|update|search|bucket)\b/,
};

const SHELL_FLAG_RE = /(?:^|[ \t])--?[A-Za-z][\w-]*(?:[= ]|$)/;
const SHELL_OP_RE = /&&|\|\||[ \t]\|[ \t]|[ \t]>>?[ \t]|2>&1/;
const SHELL_PATH_RE = /[\\/]|~|\.\.|\S+\.(?:py|js|ts|sh|ps1|json|exe|toml|yml|yaml|txt|md)\b/;

/** True when `line` is a shell command with real evidence (not a sentence starting with "make"). */
function isShellCommandLine(line: string): boolean {
  const m = line.match(SHELL_LINE_RE);
  if (!m) return false;
  const tool = m[1];
  const args = (m[2] ?? "").trim();
  const hadPrompt = /^(?:\$|>|PS |[A-Za-z]:\\)/.test(line);
  if (/^(?:Get|Set|New|Remove|Write|Invoke|Start|Stop|Import|Test)-\w+$/.test(tool)) return true;
  if (SHELL_FLAG_RE.test(args) || SHELL_OP_RE.test(args)) return true;
  const subs = SHELL_SUBCOMMANDS[tool];
  if (subs && subs.test(args)) return true;
  if ((tool === "cd" || tool === "ls" || tool === "dir" || tool === "cat" || tool === "rm" || tool === "mkdir") && args && SHELL_PATH_RE.test(args)) {
    return true;
  }
  if (/^(?:python3?|py|node|deno|bash|sh)$/.test(tool) && SHELL_PATH_RE.test(args)) return true;
  return hadPrompt && args.length > 0;
}

/** Every non-blank line is a command / continuation / comment, with at least one command. */
function looksShellCommands(lines: string[]): boolean {
  let commands = 0;
  let continued = false;
  for (const raw of lines) {
    const line = raw.trim();
    if (!line) continue;
    if (continued) {
      continued = /[\\^`]$/.test(line);
      continue;
    }
    if (/^#(?:\s|$)/.test(line)) continue;
    if (!isShellCommandLine(line)) return false;
    commands++;
    continued = /[\\^`]$/.test(line);
  }
  return commands > 0;
}

// ---------------------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------------------

const MD_CHECKLIST_RE = /^[ \t]*(?:[-*+]|\d+[.)])[ \t]+\[[ xX]\][ \t]+\S/;
const MD_HEADING_RE = /^[ \t]{0,3}#{1,6}[ \t]+\S/;
const MD_LIST_RE = /^[ \t]*(?:[-*+]|\d+[.)])[ \t]+\S/;
const MD_QUOTE_RE = /^[ \t]{0,3}>[ \t]?\S/;
const MD_TABLE_SEP_RE = /^[ \t]*\|?[ \t]*:?-{3,}:?[ \t]*(?:\|[ \t]*:?-{3,}:?[ \t]*)+\|?[ \t]*$/;

interface MarkdownEvidence {
  /** Unambiguous markdown structure: a checklist, a fenced block mixed with text, a table. */
  strong: boolean;
  /** Plausible markdown (headings, lists, quotes) that real code could also produce. */
  weak: boolean;
}

function markdownEvidence(lines: string[]): MarkdownEvidence {
  let nonEmpty = 0;
  let checklist = 0;
  let headings = 0;
  let lists = 0;
  let quotes = 0;
  let fences = 0;
  let tableSep = false;
  let pipeRows = 0;
  for (const l of lines) {
    if (!l.trim()) continue;
    nonEmpty++;
    if (FENCE_LINE_RE.test(l)) fences++;
    if (MD_CHECKLIST_RE.test(l)) checklist++;
    if (MD_HEADING_RE.test(l)) headings++;
    if (MD_LIST_RE.test(l)) lists++;
    if (MD_QUOTE_RE.test(l)) quotes++;
    if (MD_TABLE_SEP_RE.test(l)) tableSep = true;
    else if (l.includes("|")) pipeRows++;
  }
  const strong = checklist >= 1 || fences >= 2 || (tableSep && pipeRows >= 1);
  const weak =
    (headings >= 1 && nonEmpty >= 2) ||
    (lists >= 2 && lists / nonEmpty >= 0.5) ||
    quotes >= 2;
  return { strong, weak };
}

// ---------------------------------------------------------------------------------------
// Programming languages
// ---------------------------------------------------------------------------------------

const JS_SIGS: readonly Sig[] = [
  [/^[ \t]*(?:export[ \t]+)?(?:default[ \t]+)?(?:async[ \t]+)?function[ \t]*\*?[ \t]*[\w$]*[ \t]*\(/gm, 3],
  [/^[ \t]*(?:export[ \t]+)?(?:const|let|var)[ \t]+[\w$]+(?:[ \t]*:[^=\n]+)?[ \t]*=[ \t]*\S/gm, 2, 3],
  [/^[ \t]*(?:const|let|var)\b[^\n]*;[ \t]*$/gm, 1, 2],
  [/=>[ \t]*[{(\w'"`]/g, 1, 3],
  [/^[ \t]*import[ \t]+(?:[\w$*{}, \t]+[ \t]+from[ \t]+)?['"][^'"\n]+['"]/gm, 3],
  [/^[ \t]*export[ \t]+(?:default|const|let|function|class|interface|type|enum|async)\b/gm, 2],
  [/\bconsole\.(?:log|error|warn|info)\(/g, 2],
  [/\b(?:useState|useEffect|useRef|useMemo|useCallback)[ \t]*[<(]/g, 2],
  [/\bdocument\.(?:getElementById|querySelector)|\bmodule\.exports|\brequire\(['"]/g, 2],
  [/^[ \t]*(?:async[ \t]+)?class[ \t]+\w+(?:[ \t]+extends[ \t]+\w+)?[ \t]*\{/gm, 2],
];

const TS_ONLY_SIGS: readonly Sig[] = [
  [/:[ \t]*(?:string|number|boolean|void|any|unknown|never|object)(?:\[\])?[ \t]*[,;)=\n{]/g, 2, 3],
  [/^[ \t]*(?:export[ \t]+)?interface[ \t]+\w+/gm, 3],
  [/^[ \t]*(?:export[ \t]+)?type[ \t]+\w+(?:<[^>\n]*>)?[ \t]*=/gm, 3],
  [/\bas[ \t]+(?:const|string|number|unknown|any)\b/g, 2],
  [/\)[ \t]*:[ \t]*(?:Promise<[^>\n]+>|[A-Z]\w*(?:\[\])?)[ \t]*(?:=>|\{)/g, 2],
];

const PYTHON_SIGS: readonly Sig[] = [
  [/^[ \t]*(?:async[ \t]+)?def[ \t]+\w+[ \t]*\([^)\n]*\)[ \t]*(?:->[ \t]*[^:\n]+)?:[ \t]*$/gm, 3, 3],
  [/^[ \t]*class[ \t]+\w+(?:\([^)\n]*\))?[ \t]*:[ \t]*$/gm, 3],
  [/^[ \t]*from[ \t]+[\w.]+[ \t]+import[ \t]+[\w*, ()]+$/gm, 2],
  [/^[ \t]*import[ \t]+[\w.]+(?:[ \t]+as[ \t]+\w+)?(?:[ \t]*,[ \t]*[\w.]+)*[ \t]*$/gm, 2],
  [/^[ \t]*(?:elif\b[^\n]*|else|try|finally|except\b[^:\n]*):[ \t]*$/gm, 2],
  [/^[ \t]*for[ \t]+[\w, ()]+[ \t]+in[ \t]+[^\n]+:[ \t]*$/gm, 2],
  [/^[ \t]*(?:if|while|with)[ \t]+[^\n]*(?:==|!=|<=|>=|\()[^\n]*:[ \t]*$/gm, 1],
  [/\bself\.\w+/g, 2],
  [/\bprint\(/g, 1],
  [/\b__\w+__\b/g, 2],
  [/\b(?:True|False|None)\b/g, 1],
  [/^[ \t]*@\w+(?:\.\w+)*(?:\(.*\))?[ \t]*$/gm, 1],
  [/^[ \t]*(?:pass[ \t]*$|raise[ \t]+\w|assert[ \t]+\w)/gm, 1],
];

const RUST_SIGS: readonly Sig[] = [
  [/^[ \t]*(?:pub(?:\([^)\n]*\))?[ \t]+)?(?:async[ \t]+)?(?:unsafe[ \t]+)?fn[ \t]+\w+[ \t]*(?:<[^>\n]*>)?[ \t]*\(/gm, 3],
  [/\blet[ \t]+mut\b/g, 2],
  [/\b(?:println|eprintln|print|format|vec|panic|assert|assert_eq|todo|unimplemented|write|writeln|matches)!\s*[(\[{]/g, 2],
  [/#!?\[(?:derive|cfg|test|allow|warn|tokio::main)\b/g, 3],
  [/^[ \t]*(?:pub(?:\([^)\n]*\))?[ \t]+)?(?:struct|enum|trait)[ \t]+\w+/gm, 2],
  [/^[ \t]*impl(?:<[^>\n]*>)?[ \t]+\w+/gm, 3],
  [/^[ \t]*(?:pub[ \t]+)?use[ \t]+[\w:]+::[\w:{}*, \t]+;/gm, 3],
  [/\)[ \t]*->[ \t]*(?:Result|Option|Self|Vec|String|&?\w+)[^\n{]*\{/g, 2],
  [/\b(?:Some|Ok|Err)\(|\bNone\b/g, 1],
  [/\bmatch[ \t]+[^\n{]+\{/g, 1],
];

const CSHARP_SIGS: readonly Sig[] = [
  [/^[ \t]*using[ \t]+[A-Z][\w.]*;/gm, 3],
  [/^[ \t]*namespace[ \t]+[\w.]+[ \t]*[{;]?[ \t]*$/gm, 2],
  [/\bConsole\.(?:Write|WriteLine|ReadLine)\(/g, 3],
  [/\{[ \t]*get;[ \t]*(?:private[ \t]+|protected[ \t]+)?set;[ \t]*\}/g, 3],
  [/\bstring(?:\[\])?[ \t]+\w+[ \t]*[=;,)]|\bList<string>|\basync[ \t]+Task\b|\bvar[ \t]+\w+[ \t]*=[ \t]*new\b|\bnameof\(|\bforeach[ \t]*\(/g, 2],
  [/^[ \t]*\[(?:HttpGet|HttpPost|Serializable|Fact|TestMethod|Required|Route)\b[^\]\n]*\]/gm, 2],
];

const JAVA_SIGS: readonly Sig[] = [
  [/\bSystem\.out\.print(?:ln)?\(/g, 3],
  [/\bpublic[ \t]+static[ \t]+void[ \t]+main[ \t]*\(/g, 3],
  [/^[ \t]*import[ \t]+(?:static[ \t]+)?javax?\.[\w.*]+;/gm, 3],
  [/^[ \t]*package[ \t]+[a-z][\w.]*;/gm, 2],
  [/^[ \t]*@(?:Override|Autowired|Entity|Service|RestController|Component|SuppressWarnings)\b/gm, 2],
  [/\bnew[ \t]+(?:ArrayList|HashMap|HashSet|LinkedList|StringBuilder)\b|\b(?:String|Integer|List|Map)<[^>\n]*>[ \t]+\w+[ \t]*=/g, 2],
  [/\bthrows[ \t]+\w+|\bfinal[ \t]+(?:String|int|List|Map)\b/g, 1],
];

/** Shared by Java and C#: access-modified declarations. */
const ACCESS_DECL_SIG: Sig = [
  /^[ \t]*(?:public|private|protected|internal)[ \t]+(?:(?:static|sealed|abstract|async|partial|override|virtual|readonly|final)[ \t]+)*(?:class|interface|struct|enum|record|void|[\w<>\[\],?]+[ \t]+\w+[ \t]*[({=;])/gm,
  2,
];

const GO_SIGS: readonly Sig[] = [
  [/^[ \t]*package[ \t]+\w+[ \t]*$/gm, 3],
  [/^[ \t]*func[ \t]+(?:\([^)\n]*\)[ \t]*)?\w+[ \t]*\(/gm, 3],
  [/\bfmt\.(?:Print\w*|Sprint\w*|Errorf|Fprint\w*)\(/g, 3],
  [/^[ \t]*import[ \t]+(?:\(|"[\w./-]+")/gm, 2],
  [/\w[ \t]*:=[ \t]*\S/g, 1, 3],
  [/\bdefer[ \t]+\w|\bgo[ \t]+func\(|\bchan[ \t]+\w/g, 2],
  [/^[ \t]*type[ \t]+\w+[ \t]+(?:struct|interface)[ \t]*\{/gm, 3],
  [/\bif[ \t]+err[ \t]*!=[ \t]*nil\b/g, 3],
];

const CSS_SIGS: readonly Sig[] = [
  // Starts at the last word character before the brace. Matching the whole selector retries every
  // split of a long word, which takes seconds on a token.
  [/[\w-][ \t>+~.:#\[\]=]*\{[ \t]*(?:[\w-]+[ \t]*:[ \t]*[^;{}\n]+;[ \t]*){2,}\}/g, 5],
  [/^[ \t]*[.#]?[\w][\w\s>+~.:#\[\]=,*-]*\{[ \t]*$/gm, 2, 2],
  [/^[ \t]*[\w-]+[ \t]*:[ \t]*[^;{}\n]+;[ \t]*$/gm, 1, 6],
  [/^[ \t]*(?:@media|@import|@keyframes|@font-face|:root)\b/gm, 2],
];

const SQL_STARTS: readonly Sig[] = [
  [/^[ \t]*insert[ \t]+(?:or[ \t]+\w+[ \t]+)?into[ \t]+[\w."`\[\]]+[ \t]*(?:\(|values\b|select\b|default\b)/gim, 4],
  [/^[ \t]*update[ \t]+[\w."`\[\]]+[ \t]+set[ \t]+[\w."`\[\]]+[ \t]*=/gim, 4],
  [/^[ \t]*create[ \t]+(?:or[ \t]+replace[ \t]+)?(?:temp(?:orary)?[ \t]+)?table[ \t]+(?:if[ \t]+not[ \t]+exists[ \t]+)?[\w."`\[\]]+[ \t]*(?:\(|as\b)/gim, 4],
  [/^[ \t]*create[ \t]+(?:unique[ \t]+)?index[ \t]+(?:if[ \t]+not[ \t]+exists[ \t]+)?[\w."`\[\]]+[ \t]+on\b/gim, 4],
  [/^[ \t]*create[ \t]+(?:or[ \t]+replace[ \t]+)?view[ \t]+[\w."`\[\]]+[ \t]+as\b/gim, 4],
  [/^[ \t]*alter[ \t]+table[ \t]+[\w."`\[\]]+[ \t]+(?:add|drop|alter|rename|modify)\b/gim, 4],
  [/^[ \t]*drop[ \t]+table[ \t]+(?:if[ \t]+exists[ \t]+)?[\w."`\[\]]+[ \t]*;/gim, 4],
  [/^[ \t]*delete[ \t]+from[ \t]+[\w."`\[\]]+[ \t]*(?:;|where\b)/gim, 4],
  [/^[ \t]*DELETE[ \t]+FROM[ \t]+\S+[ \t]*$/gm, 4],
];

const SQL_CLAUSE_RE =
  /^[ \t]*(?:where|group[ \t]+by|order[ \t]+by|having|limit[ \t]+\d+|(?:left|right|inner|outer|cross)?[ \t]*join|values)\b/gim;

const SELECT_RE =
  /^[ \t(]*(?:with\b[^\n]*\bas[ \t]*\([ \t\n]*)?select[ \t]+(?:distinct[ \t]+|top[ \t]+\d+[ \t]+)?([^;]{1,300}?)[ \t\r\n]+from[ \t]+[\w."`\[\]#@]+/gim;

/**
 * SELECT needs more than "select … from": prose like "Select the files from the list" must not
 * look like a query. Evidence: uppercase keywords, a column-list shape, a clause, a terminator.
 */
function selectScore(text: string): number {
  let best = 0;
  let count = 0;
  for (const m of text.matchAll(SELECT_RE)) {
    const list = m[1] ?? "";
    const tail = text.slice((m.index ?? 0) + m[0].length, (m.index ?? 0) + m[0].length + 240);
    let s = 2;
    if (/\bSELECT\b/.test(m[0]) && /\bFROM\b/.test(m[0])) s += 2;
    if (/(?:^|[ \t,])\*(?:$|[ \t,])/.test(list.trim())) s += 2;
    if (list.includes(",")) s += 1;
    if (/\(|\b\w+\.\w+/.test(list)) s += 1;
    if (/\b(?:where|join|group[ \t]+by|order[ \t]+by|limit[ \t]+\d+|having)\b/i.test(tail.split(";")[0] ?? "")) {
      s += 1;
    }
    if (/^[^;\n]*;/.test(tail) || /^[ \t]*;/.test(tail)) s += 1;
    best = Math.max(best, s);
    count++;
    if (count >= 3) break;
  }
  return best + Math.max(0, count - 1);
}

function sqlScore(text: string): number {
  let s = score(text, SQL_STARTS) + selectScore(text);
  if (s >= 3) s += Math.min(3, (text.match(SQL_CLAUSE_RE) ?? []).length);
  return s;
}

const CODE_STARTER_RE =
  /^\s*(?:from|import|use|using|package|def|fn|func|function|const|let|var|class|public|private|return|if|for|while|SELECT|INSERT|UPDATE|DELETE|CREATE|WITH)\b/;

/** Fraction of non-empty lines that read like English sentences. */
function proseRatio(lines: string[]): number {
  let total = 0;
  let prose = 0;
  for (const raw of lines) {
    const line = raw.trim();
    if (!line) continue;
    total++;
    if (CODE_STARTER_RE.test(line)) continue;
    if (/[{}\[\];=<>()$*\\|`]/.test(line)) continue;
    const words = line.split(/\s+/);
    if (words.length < 6) continue;
    const lower = words.filter((w) => /^[a-z]{2,}[.,!?:]?$/.test(w)).length;
    if (lower >= 4) prose++;
  }
  return total === 0 ? 0 : prose / total;
}

interface Candidate {
  lang: DetectedLanguage;
  score: number;
  need: number;
}

function detectProgramming(text: string, lines: string[]): DetectedLanguage {
  if (proseRatio(lines) >= 0.5) return "plain";
  const nonEmpty = lines.filter((l) => l.trim()).length;
  // Longer snippets need proportionally more evidence, but plateau so real files still pass.
  const need = Math.min(3 + Math.floor(nonEmpty / 12), 8);

  const jsScore = score(text, JS_SIGS);
  const tsExtra = score(text, TS_ONLY_SIGS);
  const access = score(text, [ACCESS_DECL_SIG]);
  const candidates: Candidate[] = [
    tsExtra >= 2
      ? { lang: "typescript", score: jsScore + tsExtra, need }
      : { lang: "javascript", score: jsScore, need },
    { lang: "python", score: score(text, PYTHON_SIGS), need },
    { lang: "rust", score: score(text, RUST_SIGS), need },
    { lang: "csharp", score: score(text, CSHARP_SIGS) + access, need },
    { lang: "java", score: score(text, JAVA_SIGS) + access, need },
    { lang: "go", score: score(text, GO_SIGS), need },
    { lang: "css", score: score(text, CSS_SIGS), need: Math.max(need, 4) },
    { lang: "sql", score: sqlScore(text), need: Math.max(need, 4) },
  ];

  const passing = candidates.filter((c) => c.score >= c.need).sort((a, b) => b.score - a.score);
  if (passing.length > 0) {
    const [top, second] = passing;
    if (!second || top.score - second.score >= 2) return top.lang;
    // Two languages fit about equally well: it is code, but naming one would be a guess.
    return "code";
  }

  // Generic C-like shape: braces and semicolon-terminated statements, no named language.
  const semis = (text.match(/;[ \t]*$/gm) ?? []).length;
  const openers = (text.match(/\{[ \t]*$/gm) ?? []).length;
  const closers = (text.match(/^[ \t]*\}[ \t)]*;?[ \t]*$/gm) ?? []).length;
  if (semis >= 2 && openers >= 1 && closers >= 1 && Math.min(semis, 4) + Math.min(openers, 3) + Math.min(closers, 3) >= 6) {
    return "code";
  }
  return "plain";
}

// ---------------------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------------------

/** Classification of text that is not a single fenced block. */
function detectBody(trimmed: string): DetectedLanguage {
  if (isUrlOnlyText(trimmed)) return "plain";

  // Reliable shapes first.
  if (looksJson(trimmed)) return "json";
  if (looksMarkup(trimmed)) return "html";

  const lines = trimmed.split(/\r?\n/);

  if (looksTerminalOutput(trimmed)) {
    return RUST_HINT_RE.test(trimmed) ? "rust" : "shell";
  }

  // Markdown beats programming languages: a checklist must never become "SQL".
  const md = markdownEvidence(lines);
  if (md.strong) return "markdown";

  if (looksShellCommands(lines)) return "shell";

  const lang = detectProgramming(trimmed, lines);
  if (lang !== "plain") return lang;

  return md.weak ? "markdown" : "plain";
}

export function detectLanguage(text: string | null | undefined): DetectedLanguage {
  if (!text) return "plain";
  // Windows clipboard text is CRLF; every pattern below assumes LF line ends.
  const trimmed = text.replace(/\r\n?/g, "\n").trim();
  if (trimmed.length < 6) return "plain";

  const sample = trimmed.length > MAX_ANALYZED_CHARS ? trimmed.slice(0, MAX_ANALYZED_CHARS) : trimmed;
  const hit = cache.get(sample);
  if (hit) return hit;

  const result = detectLoneFence(sample) ?? detectBody(sample);
  if (cache.size >= CACHE_LIMIT) cache.clear();
  cache.set(sample, result);
  return result;
}

/** True for languages shown in a code block; Markdown and plain text are prose-like. */
export function isCodeLanguage(lang: DetectedLanguage): boolean {
  return lang !== "plain" && lang !== "markdown";
}

export function isCodeSnippet(content: string, contentType: string): boolean {
  if (contentType !== "text") return false;
  return isCodeLanguage(detectLanguage(content));
}

export function stripCodeFences(content: string): string {
  return content
    .replace(/^```[\w+-]*\n?/, "")
    .replace(/\n?```$/, "")
    .trimEnd();
}

export function codePreview(content: string, maxLines = 8): string {
  const cleaned = stripCodeFences(content);
  const lines = cleaned.split("\n");
  if (lines.length <= maxLines) return cleaned;
  return `${lines.slice(0, maxLines).join("\n")}\n…`;
}

export function languageLabel(lang: DetectedLanguage): string {
  const map: Record<DetectedLanguage, string> = {
    rust: "Rust",
    csharp: "C#",
    java: "Java",
    typescript: "TypeScript",
    javascript: "JavaScript",
    python: "Python",
    html: "HTML",
    css: "CSS",
    json: "JSON",
    sql: "SQL",
    go: "Go",
    shell: "Shell",
    markdown: "Markdown",
    code: "Code",
    plain: "Text",
  };
  return map[lang];
}

export function highlighterLanguage(lang: DetectedLanguage): string {
  const map: Record<DetectedLanguage, string> = {
    rust: "rust",
    csharp: "csharp",
    java: "java",
    typescript: "typescript",
    javascript: "javascript",
    python: "python",
    html: "markup",
    css: "css",
    json: "json",
    sql: "sql",
    go: "go",
    shell: "bash",
    // The Prism markdown grammar is not registered in CodePreview; plain text stays safe.
    markdown: "text",
    code: "javascript",
    plain: "text",
  };
  return map[lang];
}
