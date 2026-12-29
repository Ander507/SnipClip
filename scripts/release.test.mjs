// node --test scripts/release.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("release.mjs", import.meta.url));

function project(t, changes = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "snipclip-release-"));
  t.after(() => fs.rmSync(dir, { recursive: true }));
  const files = {
    "package.json": '{"version":"2.0.0"}',
    "package-lock.json": '{"version":"2.0.0","packages":{"":{"version":"2.0.0"}}}',
    "src-tauri/tauri.conf.json": '{"version":"2.0.0"}',
    "src-tauri/Cargo.toml": '[package]\r\nname = "snipclip"\r\nversion = "2.0.0"\r\n',
    "src-tauri/Cargo.lock": '[[package]]\nname = "other"\nversion = "9.0.0"\n\n[[package]]\nname = "snipclip"\nversion = "2.0.0"\n',
    "CHANGELOG.md": "# Changelog\r\n\r\n## [2.0.0] - soon\r\n\r\n### New\r\n\r\n- Costs $1 & more\r\n\r\n## [1.8.1]\r\n\r\n- Old\r\n",
    ".github/release-notes.md": "New in {{version}}\n\n{{changes}}\n\nInstall it\n",
    ...changes,
  };
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), text);
  }
  return (...args) => spawnSync(process.execPath, [SCRIPT, ...args], { cwd: dir, encoding: "utf8" });
}

test("the notes are those of this version only", (t) => {
  const { status, stdout } = project(t)("notes", "v2.0.0");
  assert.equal(status, 0);
  assert.equal(stdout, "New in 2.0.0\n\n### New\n\n- Costs $1 & more\n\nInstall it\n\n");
});

test("a tag that differs from the app stops the release", (t) => {
  const { status, stderr } = project(t)("notes", "v2.0.1");
  assert.equal(status, 1);
  assert.match(stderr, /Not 2\.0\.1 everywhere/);
});

test("one forgotten file stops the release and is named", (t) => {
  const { status, stderr } = project(t, { "src-tauri/Cargo.toml": 'version = "1.8.1"\n' })("notes", "v2.0.0");
  assert.equal(status, 1);
  assert.match(stderr, /Cargo\.toml: 1\.8\.1/);
  assert.doesNotMatch(stderr, /package\.json/);
});

test("a version without a changelog stops the release", (t) => {
  for (const log of ["## [1.8.1]\n\n- Old\n", "## [2.0.0]\n\n## [1.8.1]\n\n- Old\n"]) {
    const { status, stderr } = project(t, { "CHANGELOG.md": log })("notes", "v2.0.0");
    assert.equal(status, 1);
    assert.match(stderr, /CHANGELOG/);
  }
});

test("odd tags are refused", (t) => {
  const run = project(t);
  for (const tag of ["2.0.0", "v2.0", "v2.0.0;whoami", "vnext"]) assert.equal(run("notes", tag).status, 1, tag);
  assert.equal(run("notes").status, 1);
});

test("checksums", (t) => {
  const run = project(t, { "a.msi": "abc" });
  const { stdout } = run("sums", "a.msi");
  assert.match(stdout, /`a\.msi`: `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`/);
  assert.equal(run("sums", "missing.msi").status, 1);
  assert.equal(run("sums").status, 1);
});
