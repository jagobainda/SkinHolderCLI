# Mandatory rule against comments

Write no comments in source, tests, configuration, SQL, scripts, ignore files or
workflows. This includes Rust documentation attributes, commented-out code and TODOs.
Keep generated lockfiles as Cargo emits them.

- Remove existing comments when touching the surrounding code.
- Simplify the code, extract a function or improve names when intent is unclear.
- Put a non-obvious decision in [adr/](adr/) using the next four-digit number,
  a short name and Status, Context, Decision and Consequences sections.
- Separate test phases with blank lines.

Comments can drift from implementation and mislead reviewers. Verify behavior
against the code and tests.
