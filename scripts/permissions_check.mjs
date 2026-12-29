// Each window may only do what its own page uses. Follows the code of every page to the commands
// and window functions it can reach, and compares that with src-tauri/capabilities.
// Usage: node scripts/permissions_check.mjs [--print]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const SRC = path.join(ROOT, "src");
const PAGES = {
  main: "App.tsx",
  snipper: "SnipPage.tsx",
  screenshot_popup: "ScreenshotPopupPage.tsx",
  recorder_bar: "RecorderBarPage.tsx",
  command_palette: "CommandPalettePage.tsx",
  video_editor: "VideoEditorPage.tsx",
  replay_toast: "ReplayToastPage.tsx",
};
const kebab = (name) => name.replace(/_/g, "-").replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);

/** What the functions of @tauri-apps need. Unlisted ones make the check fail. */
const EVENTS = ["core:event:allow-listen", "core:event:allow-unlisten"];
const API = {
  "@tauri-apps/api/core:invoke": [],
  "@tauri-apps/api/core:convertFileSrc": [],
  "@tauri-apps/api/dpi:LogicalPosition": [],
  "@tauri-apps/api/dpi:LogicalSize": [],
  "@tauri-apps/api/window:getCurrentWindow": [],
  "@tauri-apps/api/window:primaryMonitor": ["core:window:allow-primary-monitor"],
  "@tauri-apps/api/app:getVersion": ["core:app:allow-version"],
  "@tauri-apps/api/event:listen": EVENTS,
  "@tauri-apps/api/event:emit": ["core:event:allow-emit"],
  "@tauri-apps/api/event:emitTo": ["core:event:allow-emit-to"],
  "@tauri-apps/plugin-dialog:ask": ["dialog:allow-message"],
  "@tauri-apps/plugin-dialog:message": ["dialog:allow-message"],
  "@tauri-apps/plugin-dialog:open": ["dialog:allow-open"],
  "@tauri-apps/plugin-opener:revealItemInDir": ["opener:allow-reveal-item-in-dir"],
  "@tauri-apps/plugin-process:relaunch": ["process:allow-restart"],
  "@tauri-apps/plugin-updater:check": [
    "updater:allow-check",
    "updater:allow-download-and-install",
    "core:resources:allow-close",
  ],
};
const windowTypes = fs.readFileSync(path.join(ROOT, "node_modules/@tauri-apps/api/window.d.ts"), "utf8");
const windowClass = windowTypes.slice(windowTypes.indexOf("declare class Window "));
const WINDOW = new Set([...windowClass.matchAll(/^ {4}(\w+)\(/gm)].map((m) => m[1]));

function resolve(from, spec) {
  const base = path.resolve(path.dirname(from), spec);
  return ["", ".ts", ".tsx", "/index.ts", "/index.tsx"]
    .map((end) => base + end)
    .find((f) => fs.existsSync(f) && fs.statSync(f).isFile());
}

const files = new Map();
function parse(file) {
  if (files.has(file)) return files.get(file);
  const tree = ts.createSourceFile(file, fs.readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true);
  const imports = new Map();
  const parts = new Map(); // each top-level declaration, and what it mentions
  let anonymous = 0;
  const add = (name, node) => {
    const part = { names: new Set(), invokes: new Set(), members: new Set(), lazy: [], drag: false };
    const visit = (n) => {
      if (ts.isIdentifier(n)) part.names.add(n.text);
      if (ts.isJsxAttribute(n) && n.name.getText() === "data-tauri-drag-region") part.drag = true;
      if (ts.isPropertyAccessExpression(n)) part.members.add(n.name.text);
      if (ts.isCallExpression(n) && n.expression.getText() === "invoke") {
        if (!ts.isStringLiteral(n.arguments[0])) throw new Error(`${file}: invoke without a fixed name`);
        part.invokes.add(n.arguments[0].text);
      }
      if (ts.isCallExpression(n) && n.expression.kind === ts.SyntaxKind.ImportKeyword) {
        const names = n.parent.parent?.name;
        const picked = names && ts.isObjectBindingPattern(names) ? names.elements.map((e) => e.name.text) : ["default"];
        part.lazy.push([n.arguments[0].text, picked]);
      }
      ts.forEachChild(n, visit);
    };
    visit(node);
    parts.set(name, part);
  };
  for (const n of tree.statements) {
    if (ts.isImportDeclaration(n)) {
      const from = n.moduleSpecifier.text;
      const clause = n.importClause;
      if (!clause || clause.isTypeOnly) continue;
      if (clause.name) imports.set(clause.name.text, [from, "default"]);
      for (const e of clause.namedBindings?.elements ?? []) {
        if (!e.isTypeOnly) imports.set(e.name.text, [from, (e.propertyName ?? e.name).text]);
      }
    } else if (ts.isExportDeclaration(n)) {
      for (const e of (n.moduleSpecifier && n.exportClause?.elements) || []) {
        imports.set(e.name.text, [n.moduleSpecifier.text, (e.propertyName ?? e.name).text]);
      }
    } else if (ts.isVariableStatement(n)) {
      for (const d of n.declarationList.declarations) add(ts.isIdentifier(d.name) ? d.name.text : `$${anonymous++}`, d);
    } else if (!ts.isTypeAliasDeclaration(n) && !ts.isInterfaceDeclaration(n)) {
      add(n.name?.text ?? `$${anonymous++}`, n);
    }
  }
  const result = { imports, parts };
  files.set(file, result);
  return result;
}

function needs(page) {
  const found = new Set();
  const seen = new Set();
  const follow = (file, spec, name) => {
    if (spec.startsWith("@tauri-apps/")) {
      const allowed = API[`${spec}:${name}`];
      if (!allowed) throw new Error(`Say in API what ${spec}:${name} needs`);
      allowed.forEach((p) => found.add(p));
    } else if (spec.startsWith(".")) {
      const target = resolve(file, spec);
      if (/\.tsx?$/.test(target ?? "")) use(target, name);
    }
  };
  const use = (file, name) => {
    if (seen.has(`${file}#${name}`)) return;
    seen.add(`${file}#${name}`);
    const { imports, parts } = parse(file);
    if (imports.has(name)) return follow(file, ...imports.get(name));
    const part = parts.get(name);
    if (!part) return;
    part.invokes.forEach((c) => found.add(`allow-${kebab(c)}`));
    part.lazy.forEach(([spec, names]) => names.forEach((n) => follow(file, spec, n)));
    if (part.drag) {
      found.add("core:window:allow-start-dragging");
      found.add("core:window:allow-internal-toggle-maximize");
    }
    if ([...imports.values()].some(([from]) => from === "@tauri-apps/api/window") && part.names.has("getCurrentWindow")) {
      for (const m of part.members) {
        if (!WINDOW.has(m)) continue;
        if (/^on[A-Z]|^listen$|^once$/.test(m)) EVENTS.forEach((p) => found.add(p));
        else found.add(`core:window:allow-${kebab(m)}`);
      }
    }
    part.names.forEach((n) => n !== name && use(file, n));
    for (const n of parts.keys()) if (n.startsWith("$")) use(file, n);
  };
  const file = path.join(SRC, page);
  for (const name of parse(file).parts.keys()) use(file, name);
  return found;
}

const problems = [];
const dir = path.join(ROOT, "src-tauri/capabilities");
const capabilities = fs.readdirSync(dir).map((f) => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8")));
const used = new Set();
for (const [window, page] of Object.entries(PAGES)) {
  const needed = needs(page);
  if (process.argv.includes("--print")) console.log(window, JSON.stringify([...needed].sort(), null, 2));
  const own = capabilities.filter((c) => c.windows.includes(window));
  if (own.some((c) => c.windows.some((w) => w !== window && w !== `${window}-*`))) {
    problems.push(`${window}: shares its permissions with another window`);
  }
  const allowed = new Set(own.flatMap((c) => c.permissions));
  const missing = [...needed].filter((p) => !allowed.has(p));
  const extra = [...allowed].filter((p) => !needed.has(p));
  if (missing.length) problems.push(`${window}: may not do what it needs: ${missing.join(", ")}`);
  if (extra.length) problems.push(`${window}: may do what it never uses: ${extra.join(", ")}`);
  needed.forEach((p) => used.add(p));
}

const lib = fs.readFileSync(path.join(ROOT, "src-tauri/src/lib.rs"), "utf8");
const handler = lib.slice(lib.indexOf("generate_handler!["));
const commands = [...handler.slice(0, handler.indexOf("])")).matchAll(/::(\w+),/g)].map((m) => m[1]);
const unused = commands.filter((c) => !used.has(`allow-${kebab(c)}`));
if (unused.length) problems.push(`commands no window uses: ${unused.join(", ")}`);

problems.forEach((p) => console.log("FAIL", p));
console.log(problems.length ? `${problems.length} problems` : `${Object.keys(PAGES).length} windows, 0 problems`);
process.exit(problems.length ? 1 : 0);
