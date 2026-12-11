# logweaver_remote

The filter of logweaver's marks served as a WireWeaver resource ([`logweaver_remote_api`](../logweaver_remote_api)), so that tools and agents read and replace it while the process runs.

An application serves it on a `wire_weaver_server::Server`, with `link_config()` and the `FilterServer::new` factory, on whichever listener it chooses: a local socket, TCP, or in process. A replace through it is recorded as `FilterOrigin::Remote`, so the run shows who changed the filter and when. The crate is optional: an application that sets its filter only from its own settings calls `logweaver_marks::set_filter` and does not link it.

```rust,ignore
let server = wire_weaver_server::Server::new(clock);
server.serve(logweaver_remote::link_config(), listener, logweaver_remote::FilterServer::new, shutdown).await?;
```

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
