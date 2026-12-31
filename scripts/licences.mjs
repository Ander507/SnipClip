// The licences of everything inside SnipClip, for the installer. They ask to come along with it.
// Usage: node scripts/licences.mjs          writes src-tauri/THIRD-PARTY-LICENSES.txt
//        node scripts/licences.mjs --check  fails when that file is out of date
// A package without a licence text of its own needs one in scripts/licences (from its project).
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const OUT = path.join(ROOT, "src-tauri", "THIRD-PARTY-LICENSES.txt");
const TEXTS = path.join(ROOT, "scripts", "licences");
// What is released is built for Windows
const TARGET = "x86_64-pc-windows-msvc";

const NAMES = /^(un)?licen[sc]e|^copying|^notice|^copyright|^patents/i;
const NOT_TEXT = /\.(rs|js|mjs|cjs|ts|json|toml|html|py)$/i;

// Packages that left their licence text at home: the text of their project
const FROM_PROJECT = [
  [/^rten(-|$)/, "rten"],
  [/^ocrs$/, "ocrs"],
  [/^profiling(-|$)/, "profiling"],
  [/^pulp-wasm-simd-flag$/, "pulp"],
  [/^simd_helpers$/, "simd_helpers"],
  [/^unic-/, "unic"],
  [/^webview2-com(-|$)/, "webview2-rs"],
  [/^zune-inflate$/, "zune-inflate"],
  [/^format$/, "format"],
  [/^clipboard-win$/, "clipboard-win"],
  [/^siphasher$/, "rust"], // names the Rust developers and points to their licence
];
// These licences read the same everywhere, so another package's copy will do
const SAME_TEXT = {
  "alloc-stdlib": "alloc-no-stdlib",
  selectors: "cssparser",
  flatbuffers: "xcap",
  "@tauri-apps/plugin-dialog": "tauri-plugin-dialog",
  "@tauri-apps/plugin-opener": "tauri-plugin-opener",
  "@tauri-apps/plugin-process": "tauri-plugin-process",
  "@tauri-apps/plugin-updater": "tauri-plugin-updater",
  "highlightjs-vue": null, // CC0: asks for nothing
};
// Not packages, but in the program all the same
const EXTRA = [
  ["Rust standard library", "", "MIT OR Apache-2.0", "https://github.com/rust-lang/rust", "rust"],
  ["Microsoft Edge WebView2 loader", "", "BSD-3-Clause", "https://www.nuget.org/packages/Microsoft.Web.WebView2", "webview2-loader"],
];

const clean = (text) =>
  text.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n").replace(/[ \t]+$/gm, "").replace(/^\n+|\s+$/g, "");
/** A few old files are not UTF-8. */
function read(file) {
  const bytes = fs.readFileSync(file);
  const text = bytes.toString("utf8");
  return clean(text.includes("\uFFFD") ? bytes.toString("latin1") : text);
}
/** "git+https://host/a/b.git", "git@host:a/b" and "a/b" all mean a page people can open. */
export function webAddress(url) {
  const plain = url.replace(/^git\+/, "").replace(/\.git$/, "");
  if (/^[\w.-]+\/[\w.-]+$/.test(plain)) return `https://github.com/${plain}`;
  return plain.replace(/^(ssh:\/\/)?git@([^:/]+)[:/]/, "https://$2/").replace(/^(git|http):\/\//, "https://");
}
/** Says what is allowed, instead of only naming a licence. */
const complete = (text) =>
  /permission is (hereby )?granted|permission to use|redistribution and use|terms and conditions|terms of use|grant|public domain/i.test(text);
const same = (text) => text.replace(/\s+/g, " ").toLowerCase();

function filesIn(dir, top = true) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      return ["node_modules", "target", "tests", "examples", "benches"].includes(entry.name) ? [] : filesIn(full, false);
    }
    return NAMES.test(entry.name) && !NOT_TEXT.test(entry.name) ? [{ full, name: entry.name, top }] : [];
  });
}

/** The texts to pass on. Where a package lets you choose and MIT is a choice, only that one. */
export function texts(dir, licence) {
  const files = filesIn(dir).sort((a, b) => (a.full < b.full ? -1 : 1));
  const choice = /\bMIT\b/.test(licence) && !/\bAND\b/i.test(licence);
  const own = files.filter((f) => f.top);
  const mit = choice ? own.filter((f) => /mit/i.test(f.name)) : [];
  // code of others inside the package keeps its own licence
  return [...(mit.length ? mit : own), ...files.filter((f) => !f.top)]
    .map((f) => read(f.full))
    .filter(Boolean);
}

function crates() {
  const meta = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET], {
      cwd: path.join(ROOT, "src-tauri"),
      maxBuffer: 1 << 28,
      stdio: ["ignore", "pipe", "inherit"],
    }),
  );
  const packages = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const seen = new Set();
  const queue = [meta.resolve.root];
  while (queue.length) {
    const id = queue.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const dep of nodes.get(id).deps) {
      // A "-src" package is only used while building, but its C code ends up in the program
      const inside = dep.dep_kinds.some((k) => k.kind === null) || packages.get(dep.pkg).name.endsWith("-src");
      if (inside) queue.push(dep.pkg);
    }
  }
  seen.delete(meta.resolve.root);
  return [...seen].map((id) => {
    const p = packages.get(id);
    return { name: p.name, version: p.version, licence: p.license ?? "", url: p.repository ?? p.homepage ?? (p.name === "libsqlite3-sys" ? "https://github.com/rusqlite/rusqlite" : ""), dir: path.dirname(p.manifest_path) };
  });
}

function modules() {
  const lock = JSON.parse(fs.readFileSync(path.join(ROOT, "package-lock.json"), "utf8")).packages;
  return Object.entries(lock)
    // Tailwind is a tool, but its base styles are in the pages
    .filter(([key, p]) => key && (!p.dev || key === "node_modules/tailwindcss"))
    .filter(([key, p]) => !p.optional || fs.existsSync(path.join(ROOT, key)))
    .map(([key, p]) => {
      const dir = path.join(ROOT, key);
      const own = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8"));
      const url = (typeof own.repository === "string" ? own.repository : own.repository?.url) ?? own.homepage ?? "";
      return {
        name: key.replace(/^.*node_modules\//, ""),
        version: p.version,
        licence: p.license ?? "MIT",
        url: webAddress(url),
        dir,
      };
    });
}

export function build(list) {
  const byName = new Map(list.map((p) => [p.name, p]));
  const groups = new Map(); // text -> { text, packages }
  const missing = [];
  for (const p of list) {
    let found = p.text ? [p.text] : texts(p.dir, p.licence);
    if (!found.some(complete)) {
      const project = FROM_PROJECT.find(([name]) => name.test(p.name));
      if (project) found = [...found, clean(fs.readFileSync(path.join(TEXTS, `${project[1]}.txt`), "utf8"))];
      else if (SAME_TEXT[p.name] === null) found = [`${p.licence}: no conditions.`];
      else if (SAME_TEXT[p.name]) {
        const from = byName.get(SAME_TEXT[p.name]);
        if (from) found = [...found, ...texts(from.dir, from.licence)];
      }
    }
    if (!found.some(complete) && SAME_TEXT[p.name] !== null) missing.push(`${p.name} ${p.version} (${p.licence})`);
    for (const text of found) {
      const key = same(text);
      if (!groups.has(key)) groups.set(key, { text, packages: new Set() });
      groups.get(key).packages.add(`${p.name} ${p.version}`.trim());
    }
  }
  if (missing.length) throw new Error(`No licence text for:\n  ${missing.join("\n  ")}\nPut one in scripts/licences.`);
  const line = "=".repeat(80);
  const order = (a, b) => (a.toLowerCase() < b.toLowerCase() ? -1 : 1);
  const index = list.map((p) => [`${p.name} ${p.version}`.trim(), p.licence, p.url].filter(Boolean).join("  |  ")).sort(order);
  const parts = [...groups.values()]
    .map((g) => ({ text: g.text, names: [...g.packages].sort(order) }))
    .sort((a, b) => order(a.names[0] + a.text, b.names[0] + b.text));
  return [
    "SnipClip is released under the MIT licence. It contains the work below, which keeps its own",
    "licences. First a list with where to find the source, then the licence texts.",
    "",
    "This file is made by scripts/licences.mjs.",
    "",
    line,
    ...new Set(index),
    ...parts.flatMap((p) => ["", line, p.names.join(", "), line, "", p.text]),
    "",
  ].join("\n");
}

export function everything() {
  const extra = EXTRA.map(([name, version, licence, url, file]) => ({
    name, version, licence, url, text: clean(fs.readFileSync(path.join(TEXTS, `${file}.txt`), "utf8")),
  }));
  return [...crates(), ...modules(), ...extra];
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const list = everything();
  const text = build(list);
  if (process.argv.includes("--check")) {
    const now = fs.existsSync(OUT) ? fs.readFileSync(OUT, "utf8").replace(/\r\n/g, "\n") : "";
    if (now !== text) {
      const old = new Set(now.split("\n"));
      const changed = text.split("\n").filter((l) => l.includes("  |  ") && !old.has(l));
      console.error(`THIRD-PARTY-LICENSES.txt is out of date. Run: node scripts/licences.mjs\n${changed.slice(0, 20).join("\n")}`);
      process.exit(1);
    }
    console.log(`licences: ${list.length} packages, up to date`);
  } else {
    fs.writeFileSync(OUT, text);
    console.log(`licences: ${list.length} packages, ${Math.round(text.length / 1024)} KB`);
  }
}
