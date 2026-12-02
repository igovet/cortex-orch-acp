import { expect, it } from "vitest";
import { bareFileReference, fileReference } from "../src/result-links";
import { paintSlash } from "../src/markdown-field";
import { paintMarkdown } from "../src/markdown";

it("does not read a lone slash word or a number as a file in prose", () => {
  for (const text of ["/skill-management", "/help", "3/4.5", "and/or", "2026/11/30", "км/ч"]) expect(fileReference(text), text).toBeUndefined();
});

it("still reads real paths and explicit destinations as files", () => {
  expect(fileReference("/etc/hosts")).toEqual({ path: "/etc/hosts", line: undefined, column: undefined });
  expect(fileReference("/home/me")).toBeTruthy();
  expect(fileReference("./a")).toBeTruthy();
  expect(fileReference("src/a.ts:12:3")).toEqual({ path: "src/a.ts", line: 12, column: 3 });
  expect(fileReference("/notes.md")).toBeTruthy();
  expect(fileReference("/skill-management", true)).toBeTruthy();
  expect(bareFileReference("README.md")).toBeTruthy();
});

it("marks a registered line-leading slash word and tells unknown ones apart", () => {
  const kind = (n: string) => n === "skill-management" ? "skill" as const : n === "clear" ? "command" as const : "unknown" as const;
  const mark = (t: string) => paintSlash(paintMarkdown(t)[0], kind).runs.filter(r => r.cls.includes("md-slash")).map(r => `${r.text}|${r.cls}`);
  expect(mark("/skill-management Create it")).toEqual(["/skill-management|md-slash md-slash-skill"]);
  expect(mark("  /clear")).toEqual(["/clear|md-slash md-slash-command"]);
  expect(mark("/nope")).toEqual(["/nope|md-slash md-slash-unknown"]);
  expect(mark("see /skill-management")).toEqual([]);
  expect(mark("/etc/hosts")).toEqual([]);
  expect(paintSlash(paintMarkdown("/skill-management")[0], () => undefined).runs.some(r => r.cls.includes("md-slash"))).toBe(false);
});
