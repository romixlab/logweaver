# logweaver_answer

Questions about logs and their answers, as types that travel between PCs.

A `Question` names a time window, what it is about and what is wanted. An `Answer` holds the lines, failures, changes and runs that match. It also lists its gaps: what it could not read or does not know.

The crate does no I/O. `logweaver_query` answers questions from the runs of one PC, and merges the answers of several.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
