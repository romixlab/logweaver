# logweaver_remote_api

The WireWeaver API of logweaver's remote filter: what a tool or an agent links to read, replace and boost the filter of a running process.

`filter` answers the directives in force. `set_filter` puts new ones in force and answers them as the process reads them back, or refuses them with `FilterRefused`. `boost` raises the filter for a while, everywhere or inside spans of one name, and the filter before comes back by itself. `boosts` lists those in force, and `end_boost` ends one early.

The process serves the API with `logweaver_remote`; a tool generates its client from `LogFilterApi`. The API is on wire line w0, the design line: calls only, no saved data. `tests/it/evolution.rs` checks the source against `api_snapshots/`.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
