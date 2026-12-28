// Regression fixtures for clipboard content detection (no test runner in this repo).
//
//   node --experimental-strip-types scripts/detect-fixtures.mjs
//
// Imports the pure detection modules straight from TypeScript with Node's type stripping,
// asserts the label each fixture must get, and exits non-zero on any mismatch.
import { detectLanguage, languageLabel } from "../src/lib/codeDetect.ts";
import { detectSmartContent } from "../src/lib/contentDetect.ts";
import { isLinkItem, isUrlOnlyText } from "../src/lib/urls.ts";

const OBSERVED_CHECKLIST = [
  "- [ ] P0: Fix missing sidebar counts (1 · #01–08)",
  "- [ ] P0: Replace the slow history query (2 · #09–12)",
  "- [x] P1: Update the settings panel from the design review",
  "- [ ] P1: Select the right export format from the menu",
].join("\n");

const LONG_PROSE_WITH_URL =
  "We reviewed the clipboard history yesterday and agreed that the sidebar counts are wrong. " +
  "See https://example.com/issues/42 for the full thread, and please update the notes from the " +
  "meeting so that everyone can fix the remaining items before the release. "
    .repeat(1)
    .concat(
      "The team will select the best option from the list and then delete the old entries from the archive. ".repeat(
        40
      )
    );

// label = what languageLabel(detectLanguage(text)) must return.
const LABEL_CASES = [
  ["observed checklist", OBSERVED_CHECKLIST, "Markdown"],
  ["observed checklist (CRLF)", OBSERVED_CHECKLIST.replace(/\n/g, "\r\n"), "Markdown"],
  ["single checklist item", "- [x] ship it", "Markdown"],
  ["headings + bullets", "# Release notes\n\n## Fixes\n- sidebar counts\n- paste bug\n", "Markdown"],
  ["numbered list", "1. open the app\n2. copy some text\n3. check the history\n", "Markdown"],
  [
    "markdown with fenced code",
    "## Usage\n\nRun it like this:\n\n```sql\nSELECT id FROM users;\n```\n\nThat is all.",
    "Markdown",
  ],
  ["markdown table", "| a | b |\n|---|---|\n| 1 | 2 |", "Markdown"],
  [
    "real SQL query",
    "SELECT u.id, u.name FROM users u WHERE u.age > 21 ORDER BY u.name;",
    "SQL",
  ],
  [
    "multi-line SQL",
    "SELECT id, name\nFROM users\nWHERE active = 1\nORDER BY name;",
    "SQL",
  ],
  ["INSERT INTO", "INSERT INTO users (id, name) VALUES (1, 'a');", "SQL"],
  ["CREATE TABLE", "CREATE TABLE users (\n  id INTEGER PRIMARY KEY,\n  name TEXT\n);", "SQL"],
  ["UPDATE SET", "UPDATE users SET name = 'b' WHERE id = 1;", "SQL"],
  [
    "TypeScript function",
    "export function add(a: number, b: number): number {\n  return a + b;\n}",
    "TypeScript",
  ],
  [
    "JavaScript snippet",
    "import fs from 'fs';\nconst data = fs.readFileSync('a.txt');\nconsole.log(data);",
    "JavaScript",
  ],
  [
    "Rust function",
    'pub fn greet(name: &str) -> String {\n    let mut s = String::new();\n    s.push_str(name);\n    println!("{}", s);\n    s\n}',
    "Rust",
  ],
  [
    "Python function",
    "def add(a, b):\n    return a + b\n\nclass Foo:\n    def run(self):\n        print(self.x)\n",
    "Python",
  ],
  ["JSON object", '{"name": "snipclip", "version": 1, "tags": ["a", "b"]}', "JSON"],
  ["JSON array", '[{"id": 1}, {"id": 2}]', "JSON"],
  ["shell command", 'git commit -m "x" && npm run build', "Shell"],
  ["shell with prompt", "$ cargo test --lib", "Shell"],
  ["PowerShell pipeline", "Get-ChildItem -Recurse | Select-Object Name", "Shell"],
  ["fenced block keeps its language", "```rust\nfn main() {}\n```", "Rust"],
  ["HTML", "<div class=\"a\"><p>hello</p></div>", "HTML"],
  ["CSS", ".card { color: red; margin: 0; padding: 4px; }", "CSS"],
  // Plain text: never guess a language.
  ["English sentence", "Please update the report from last week and fix the typo before lunch.", "Text"],
  ["prose with SQL-ish words", "Select the files from the list and delete the old ones from disk.", "Text"],
  ["prose starting with Create table", "Create table of contents for the final document", "Text"],
  ["prose mentioning make and git", "make sure git is installed before you start the tutorial", "Text"],
  ["long prose containing a URL", LONG_PROSE_WITH_URL, "Text"],
  ["single bullet is uncertain", "- remember to buy milk", "Text"],
  ["plain URL", "https://example.com/a/b?c=1", "Text"],
  ["short text", "hi", "Text"],
];

const failures = [];
let checks = 0;

function expectEqual(name, actual, expected) {
  checks++;
  if (actual !== expected) failures.push(`${name}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}

for (const [name, text, expected] of LABEL_CASES) {
  expectEqual(`label/${name}`, languageLabel(detectLanguage(text)), expected);
}

// URL / link rules.
const URL_CASES = [
  ["single URL", "https://example.com/path", true],
  ["URL with trailing slash and whitespace", "  https://example.com/  \n", true],
  ["www URL", "www.example.com", true],
  ["few URL lines", "https://a.com\nhttps://b.com/x\nhttps://c.com", true],
  ["paragraph containing a URL", "Look at https://example.com for details", false],
  ["URL then prose line", "https://example.com\nthis is the explanation", false],
  ["markdown link only", "[docs](https://example.com)", false],
  ["checklist with URL", "- [ ] read https://example.com/x", false],
  ["too many URL lines", Array.from({ length: 9 }, (_, i) => `https://a.com/${i}`).join("\n"), false],
  ["long text starting with URL", `https://example.com ${"word ".repeat(900)}`, false],
];
for (const [name, text, expected] of URL_CASES) {
  expectEqual(`url/${name}`, isUrlOnlyText(text), expected);
  expectEqual(`isLinkItem(text)/${name}`, isLinkItem("text", text), expected);
}
// Old rows stored as "link" for any text starting with a URL are re-judged by content.
expectEqual("isLinkItem(stored link, long text)", isLinkItem("link", LONG_PROSE_WITH_URL), false);
expectEqual("isLinkItem(stored link, url)", isLinkItem("link", "https://example.com"), true);
expectEqual("isLinkItem(image)", isLinkItem("image", "https://example.com"), false);

// Existing smart formats keep working.
expectEqual("smart/hex", detectSmartContent("#ff8800"), "hex");
expectEqual("smart/json", detectSmartContent('{"a": 1}'), "json");
expectEqual("smart/timestamp", detectSmartContent("1700000000"), "timestamp");
expectEqual("smart/plain", detectSmartContent("hello world"), "plain");

// Detection runs for every clip in the list, so no text may make it slow: one 2,000-character
// token used to take over a second and froze the window.
for (const [name, unit] of [
  ["word", "x"],
  ["digits", "7"],
  ["base64", "aB3x9Zq+/"],
  ["dashes", "a-"],
  ["words", "a "],
  ["lines", "a\n"],
  ["indented lines", "  a: b;\n"],
  ["comma list", "a,"],
  ["blank lines", " \n"],
  ["tags", "<a "],
  ["quotes", "'a"],
  ["selectors", ".a > #b:c "],
  ["braces", "a{"],
  ["declarations", "a:b;"],
]) {
  const text = unit.repeat(Math.ceil(12_000 / unit.length));
  const start = performance.now();
  detectLanguage(text);
  const ms = performance.now() - start;
  expectEqual(`speed/${name} (${ms.toFixed(0)} ms, limit 200)`, ms < 200, true);
}
for (const css of ["a{b:c;d:e;}", ".btn:hover > a[x=y] { color: red; margin: 0; }", "#x-y{a:b; c:d; }"]) {
  expectEqual(`css one-liner ${css}`, detectLanguage(css), "css");
}

if (failures.length > 0) {
  console.error(`detect-fixtures: ${failures.length} of ${checks} checks FAILED`);
  for (const f of failures) console.error(`  - ${f}`);
  process.exit(1);
}
console.log(`detect-fixtures: all ${checks} checks passed`);
