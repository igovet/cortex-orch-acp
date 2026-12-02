// Structural test only: jsdom cannot paint, so this cannot prove that stripes are gone. It pins the shared icon rule properties the
// fix relies on. The defect (a one-device-pixel line along the right and bottom edge of icons, seen after pasting long text into the
// composer) was reproduced only in WebKitGTK on a Wayland compositor with a fractional display scale of 1.5 and 1.75 (an integer-scale
// buffer the compositor shrinks), never on X11 or at an integer scale: the currentColor fill reaches one device pixel beyond the mask
// tile. Keeping the fill half a pixel inside the box removed the line in every capture (.workspace-build/icon-repro/real/).
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const read = (name: string) => readFileSync(resolve(process.cwd(), "src", name), "utf8");
const mockup = read("mockup-styles.css");
const workspace = read("workspace.css");
const rule = mockup.split("\n").find(line => /^\.i \{/.test(line)) ?? "";

describe("shared icon rule", () => {
  it("exists exactly once", () => {
    expect(rule).not.toBe("");
    expect(mockup.split("\n").filter(line => /^\.i \{/.test(line))).toHaveLength(1);
  });
  it.each([
    ["fill is a gradient kept half a pixel inside the box on every side", /background: linear-gradient\(currentColor, currentColor\) center \/ calc\(100% - 1px\) calc\(100% - 1px\) no-repeat/],
    ["mask tile is the whole box, not inset, so the artwork is not scaled", /-webkit-mask: var\(--m\) center \/ contain no-repeat; mask: var\(--m\) center \/ contain no-repeat/],
    ["fixed square box", /width: 16px; height: 16px/],
  ])("%s", (_name, pattern) => {
    expect(rule).toMatch(pattern);
  });
  it("does not paint the fill over the whole box with a plain colour", () => {
    expect(rule).not.toMatch(/background: currentColor/);
  });
  it("leaves the inline loader icon unfilled and unmasked", () => {
    expect(workspace).toMatch(/\.i\.ws-loader \{ background: none; -webkit-mask: none; mask: none;/);
  });
});

describe("icon masks", () => {
  // `contain` fills the box exactly only for a square tile; every icon artwork stays inside the half-pixel margin of the fill
  // (checked by rendering the whole set at 16, 14 and 12 px with and without the inset: identical pixels).
  const masks = [...(mockup + "\n" + workspace).matchAll(/^\.i-([a-z0-9-]+)\{--m:url\("data:image\/svg\+xml,([^"]*)"\)\}/gm)];
  it("finds the icon set", () => {
    expect(masks.length).toBeGreaterThan(80);
  });
  it.each(masks.map(m => [m[1], m[2]]))("%s is a 24 x 24 tile", (_name, svg) => {
    expect(svg).toMatch(/viewBox='0 0 24 24'/);
  });
});
