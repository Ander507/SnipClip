// Used by .github/workflows/release.yml.
//   node scripts/release.mjs notes v2.0.0      checks the version everywhere, prints the release notes
//   node scripts/release.mjs sums FILE...      prints a checksum and a VirusTotal link for each file
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const read = (file) => fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n");

function notes(tag) {
  const version = tag?.match(/^v(\d+\.\d+\.\d+)$/)?.[1];
  if (!version) throw `The tag has to look like v2.0.0, not ${tag}`;

  const lock = JSON.parse(read("package-lock.json"));
  const found = {
    "package.json": JSON.parse(read("package.json")).version,
    "package-lock.json": lock.version,
    'package-lock.json, packages[""]': lock.packages[""].version,
    "src-tauri/tauri.conf.json": JSON.parse(read("src-tauri/tauri.conf.json")).version,
    "src-tauri/Cargo.toml": read("src-tauri/Cargo.toml").match(/^version = "(.+)"$/m)?.[1],
    "src-tauri/Cargo.lock": read("src-tauri/Cargo.lock").match(/^name = "snipclip"\nversion = "(.+)"$/m)?.[1],
  };
  const wrong = Object.entries(found).filter(([, v]) => v !== version);
  if (wrong.length) throw `Not ${version} everywhere:\n${wrong.map(([f, v]) => `  ${f}: ${v}`).join("\n")}`;

  // "## [2.0.0] ..." up to the next version
  const section = read("CHANGELOG.md").split(/^## /m).find((s) => s.startsWith(`[${version}]`));
  const changes = section?.slice(section.indexOf("\n")).trim();
  if (!changes) throw `CHANGELOG.md says nothing about ${version}`;
  return read(".github/release-notes.md").replace("{{version}}", () => version).replace("{{changes}}", () => changes);
}

function sums(files) {
  if (!files.length) throw "No files given";
  return files
    .map((file) => {
      const hash = createHash("sha256").update(fs.readFileSync(file)).digest("hex");
      return `- \`${path.basename(file)}\`: \`${hash}\` ([VirusTotal](https://www.virustotal.com/gui/file/${hash}))`;
    })
    .join("\n");
}

const [command, ...args] = process.argv.slice(2);
try {
  if (command === "notes") console.log(notes(args[0]));
  else if (command === "sums") console.log(`\n### Checksums (SHA-256)\n\n${sums(args)}`);
  else throw "Use: release.mjs notes TAG | sums FILE...";
} catch (e) {
  console.error(typeof e === "string" ? e : e.message);
  process.exit(1);
}
