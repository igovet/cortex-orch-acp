import { expect, it } from "vitest";
import { bareFileReference, fileReference } from "../src/result-links";

// Prose tokens (`explicit` false) that are not file references. `13:20` used to pass as path "13" with line 20.
const notLinks = [
  // clock times, dates, numbers, versions, units
  "13:20", "13:20:05", "3:2", "10:0", "12:30:45:10", "2026-12-01", "2026/11/30", "42", "3.14", "95%", "1.0.6", "UTC", "example.com", "example.co.uk", "example.de", "example.co.uk/docs", "example.com/docs", "1.5/2.5",
  // ratios and fractions, with and without a numeric suffix
  "16/9", "16/9:1", "3/4.5", "3/4.5:6", "/16/9", "/16/9:1", "./16/9:1", "1/2/3:4",
  // slash words
  "a/b", "/help", "/skill-management", "and/or", "TCP/IP", "w/o", "км/ч",
  // hosts, ports, sizes, ranges
  "127.0.0.1:8080", "1920x1080", ">=1.2", "^1.2.x",
];
// Genuine references keep their path, line and column.
const links: [string, { path: string; line?: number; column?: number; tentative?: true }][] = [
  ["src/a.ts", { path: "src/a.ts" }],
  ["src/app.ts:42", { path: "src/app.ts", line: 42 }],
  ["crates/x/src/lib.rs:12", { path: "crates/x/src/lib.rs", line: 12 }],
  ["crates/x/src/y.rs:12:5", { path: "crates/x/src/y.rs", line: 12, column: 5 }],
  ["/abs/path:10:5", { path: "/abs/path", line: 10, column: 5 }],
  ["/abs/path/file.md", { path: "/abs/path/file.md" }],
  ["/etc/hosts", { path: "/etc/hosts" }],
  ["/notes.md", { path: "/notes.md" }],
  ["./script.sh", { path: "./script.sh" }],
  ["../external/notes.txt:12:3", { path: "../external/notes.txt", line: 12, column: 3 }],
  ["~/notes/todo.md", { path: "~/notes/todo.md" }],
  ["./a/b.rs#L7", { path: "./a/b.rs", line: 7 }],
  ["src/Makefile:3", { path: "src/Makefile", line: 3 }],
  [".gitignore:2", { path: ".gitignore", line: 2, tentative: true }],
  ["README.md:3", { path: "README.md", line: 3, tentative: true }],
  ["Makefile:3", { path: "Makefile", line: 3, tentative: true }],
  ["Makefile:9", { path: "Makefile", line: 9, tentative: true }],
  ["justfile:12", { path: "justfile", line: 12, tentative: true }],
  ["Dockerfile:1", { path: "Dockerfile", line: 1, tentative: true }],
  ["LICENSE:4", { path: "LICENSE", line: 4, tentative: true }],
  // ambiguous: a link only when the checkout lists exactly that path
  ["src/README:3", { path: "src/README", line: 3, tentative: true }],
  ["manifest.app:2", { path: "manifest.app", line: 2, tentative: true }],
  ["example.com:8080", { path: "example.com", line: 8080, tentative: true }],
  ["example.com/docs/start.html", { path: "example.com/docs/start.html", tentative: true }],
  ["example.com/docs:3", { path: "example.com/docs", line: 3, tentative: true }],
  ["a/b:3", { path: "a/b", line: 3, tentative: true }],
  ["TCP/IP:80", { path: "TCP/IP", line: 80, tentative: true }],
  ["reports/2026.csv", { path: "reports/2026.csv", tentative: true }],
  ["2026/12/01/01.csv:3", { path: "2026/12/01/01.csv", line: 3, tentative: true }],
  // These could be literal file names with a line suffix, but remain text without an exact checkout entry.
  ["v1.0.6:3", { path: "v1.0.6", line: 3, tentative: true }],
  ["1.0.6-beta.2:4", { path: "1.0.6-beta.2", line: 4, tentative: true }],
  ["1.2.x:3", { path: "1.2.x", line: 3, tentative: true }],
  ["note:5", { path: "note", line: 5, tentative: true }],
  ["localhost:3000", { path: "localhost", line: 3000, tentative: true }],
  ["1920x1080:2", { path: "1920x1080", line: 2, tentative: true }],
  // hosts with any top-level domain, not an allowlist
  ["example.co.uk/docs/start.html", { path: "example.co.uk/docs/start.html", tentative: true }],
  ["example.de/docs/start.html", { path: "example.de/docs/start.html", tentative: true }],
  ["www.example.org.au/a/b.html", { path: "www.example.org.au/a/b.html", tentative: true }],
  ["example.de:8080", { path: "example.de", line: 8080, tentative: true }],
  ["192.168.0.1/docs/start.html", { path: "192.168.0.1/docs/start.html", tentative: true }],
  ["пример.рф/docs/start.html", { path: "пример.рф/docs/start.html", tentative: true }],
  // not host-like: a hidden directory and a versioned directory stay certain
  [".github/workflows/ci.yml", { path: ".github/workflows/ci.yml" }],
  ["v1.2/file.ts", { path: "v1.2/file.ts" }],
  ["docs/api.v2/spec.md", { path: "docs/api.v2/spec.md" }],
];

it.each(notLinks)("prose token %s is not a file reference", token => {
  expect(fileReference(token)).toBeUndefined();
});

it.each(links)("prose token %s is a file reference", (token, expected) => {
  expect(fileReference(token)).toMatchObject(expected);
});

it("ambiguous references never claim certainty (no `tentative` flag would make them links without checkout evidence)", () => {
  for (const token of ["src/README:3", "manifest.app:2", "example.com/docs/start.html", "example.co.uk/docs/start.html", "example.de/docs/start.html", "TCP/IP:80"]) expect(fileReference(token)?.tentative).toBe(true);
  for (const token of ["src/app.ts:42", "~/notes/todo.md", "/abs/path/file.md", "v1.2/file.ts"]) expect(fileReference(token)?.tentative).toBeUndefined();
});

it("extensionless root names are references only with a line suffix, and then only tentatively", () => {
  expect(fileReference("justfile")).toBeUndefined();
  expect(bareFileReference("Makefile")).toMatchObject({ path: "Makefile", tentative: true });
});

it("an explicit Markdown destination is still accepted as the author wrote it", () => {
  expect(fileReference("13:20", true)).toBeDefined();
  expect(fileReference("src/app.ts:42", true)).toMatchObject({ path: "src/app.ts", line: 42 });
});
