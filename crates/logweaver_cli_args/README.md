# logweaver_cli_args

The arguments of the [`logweaver`](../logweaver_cli) command as clap types. A command is a struct with its own help and examples; [`AskArgs`](src/lib.rs) holds what they share: the window, the filter and the limits.

Another tool that relays questions takes the same arguments from here, so both commands read alike.
