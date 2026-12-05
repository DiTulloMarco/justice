# ADR-0004: Project format

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** docs/project-format.md

## Context

A DAW project contains structured data (tracks, clips, notes, devices, automation) and references to large binary assets (recorded and imported audio). It must be:

- Robust to crashes and partial writes.
- Inspectable and diffable by humans.
- Versioned and migratable.
- Portable across machines, with assets traveling with the project.
- Fast enough to save frequently.

Candidates were a single binary file, a single JSON file, SQLite, and a directory with a JSON document plus asset folders.

## Decision

A project is a **directory**:

```text
MyProject/
├── MyProject.jstc
├── samples/
├── renders/
├── backups/
└── cache/
```

The document is UTF-8 JSON with an envelope:

```json
{
  "format": "justice-project",
  "schema_version": 1,
  "app_version": "0.1.0",
  "project": { ... }
}
```

- Saves are atomic: temp file, fsync, rename.
- The previous document is copied to `backups/` before overwrite.
- Assets are copied into `samples/` and referenced by relative path.
- `cache/` is regenerable and may be deleted.
- Schema changes are migrated explicitly; newer schemas fail loudly.

The extension `.jstc` is stable even if the internal encoding changes in a future version.

## Consequences

Positive:

- Human-readable and diffable.
- Assets are explicit and portable.
- Backups and autosave are simple.
- No database lock-in or corruption-prone single file.
- Easy to test with fixtures.

Negative:

- More files and directories than a single project file.
- JSON is larger and slower than a binary format; large projects may need compression or a binary sidecar later.
- Users can edit the JSON and create invalid states; validation must be strict.
- Renaming a project requires a "Save As" flow rather than a simple file rename.

## Alternatives considered

- **Single JSON file:** simple, but embedded audio would bloat it and partial writes are riskier.
- **SQLite:** strong querying and transactions, but opaque, harder to diff, and overkill for a document model.
- **Custom binary:** fast and compact, but high implementation cost and poor debuggability.
- **Zip container:** portable, but assets are hidden and incremental saves are awkward. The directory layout is easier to inspect and back up.
