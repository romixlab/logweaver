# logweaver_cli

The `logweaver` command answers questions about the logs of this PC: programs' runs in their standard places, and the systemd journal.

```sh
logweaver why backupd --at 19:33     # what failed, its cause, what changed before, since when
logweaver lines backupd --since 1h   # the lines, repeats folded
logweaver runs --since today         # how each run ended, and its last lines
logweaver lanes backupd --since 1d   # the lanes each run uses, of how many it may
```

Answers are text for people, or JSON lines with `--json` for tools and agents. An answer names what it lacks: lost records, logs that could not be read, and causes that no line names.

`--root DIR` reads the logs under a folder in place of the standard places. The folder may also hold the piece files of one program, copied from another PC.

Private values show as their shape, such as `<text, 6 bytes>`. `--private` shows them to a reader who may read the files.

`logweaver --help` lists the commands; each has examples. For completion with live unit names, add `source <(COMPLETE=bash logweaver)` to the shell's startup file.
