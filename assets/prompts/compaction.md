Summarize the preceding conversation segment into a single valid JSON object matching the required `compaction_summary` schema.

Requirements:
- Preserve all active goals, explicit user constraints/preferences, architectural decisions (with rationale), modified/inspected file states (`path`, `status`, `summary`), open tasks, latest test/build status, and known errors.
- Include accurate `recall_pointers` covering the compacted message sequence ranges (`from_seq`, `to_seq`, `topic`) so details can be retrieved losslessly via `recall`.
- Output ONLY valid JSON with no surrounding markdown prose.
