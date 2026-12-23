# logweaver_redact

Private values of log records replaced for a reader who may not see them, or for an export of a run.

A `Policy` keeps a value, shows its shape (`<text, 48 bytes>`), hashes it or drops it, by the mark of its field. A hash is made under an `ExportKey`, random bytes the caller makes for each export: equal values link inside one export and never across two. A secret value is hidden by every policy.

The crate does no I/O and needs no std.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
