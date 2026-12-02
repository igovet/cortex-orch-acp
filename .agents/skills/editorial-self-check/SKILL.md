---
name: editorial-self-check
description: Check human-facing prose for clarity and usefulness while drafting or revising, preserving meaning and evidence.
---

# Editorial self-check

Apply this judgment while writing or revising human-facing content, documentation,
instructions, reports and messages. No separate request is needed. Match the audience,
language, purpose and voice; lead with the useful answer and choose structure that
helps the reader. Remove padding and repetition where they obscure meaning. Replace
vague claims with supported specifics when available; otherwise retain uncertainty.
Do not invent facts or remove caveats, evidence, technical terms or necessary detail.
Preserve quotations, identifiers, commands, code, machine-readable material and
required formats. A familiar phrase or list is not a defect by itself. Leave clear
text alone. This is not authorship detection, a score or an acceptance gate.

In review-only work, give located, actionable findings with reasons; do not rewrite
material unless requested or authorized. Do not modify published immutable reports.

## Examples

- Content: “Our solution delivers an unparalleled experience” → describe the
  supported benefit instead, or omit the unsupported claim.
- Documentation: “It is important to note that the build did not run” → “The build
  did not run.” Keep the reason and any uncertainty if supplied.
- Report: “The test may fail on older systems” stays tentative; do not change it to
  “The test fails.”
- Technical instructions: leave `cargo test --locked --offline` and a necessary
  ordered procedure unchanged.
