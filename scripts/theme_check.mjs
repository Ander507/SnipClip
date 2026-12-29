// Checks that text can be read in every theme (WCAG AA, 4.5 to 1). Run: node scripts/theme_check.mjs
import { ACCENTS, THEME_PRESETS, accentText, contrast, getPresetThemeColors, presetColors } from "../src/lib/theme.ts";

const palettes = THEME_PRESETS.map((p) => [p.name, presetColors(p)]);
for (const mode of ["dark", "light"])
  for (const a of ACCENTS) palettes.push([`${mode} with ${a.label}`, getPresetThemeColors(mode, a.id)]);

let failed = 0;
for (const [name, c] of palettes) {
  const texts = { fg: c.fg, fgSecondary: c.fgSecondary, fgMuted: c.fgMuted, fgFaint: c.fgFaint, danger: c.danger, accentText: accentText(c) };
  for (const [text, color] of Object.entries(texts))
    for (const surface of ["app", "raised", "hover", "muted", "inset"]) {
      const ratio = contrast(color, c[surface]);
      if (ratio >= 4.5) continue;
      failed++;
      console.log(`FAIL  ${name}: ${text} ${color} on ${surface} ${c[surface]} is ${ratio.toFixed(1)}`);
    }
  if (contrast(c.accentFg, c.accent) < 4.5) {
    failed++;
    console.log(`FAIL  ${name}: text on the accent`);
  }
}
console.log(`${palettes.length} palettes, ${failed} problems`);
process.exit(failed ? 1 : 0);
