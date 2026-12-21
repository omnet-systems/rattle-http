# Rattle HTTP

A strict, fast HTTP/1.1 backend framework written in the Rust dialect of [Rattle](https://github.com/anthropics/rattle) and built by the Rattle compiler, with no dependencies beyond Rattle's standard library.

```rust
#![dialect(Rust)]

use rattle_http::json;
use rattle_http::{App, Config, Request, Response};

fn main() {
    let mut app = App::new();
    app.get("/hello/:name", |request: &Request| {
        let name = request.param("name").unwrap_or("world");
        Response::json(200, &json::object().with("hello", name))
    });
    if let Err(error) = app.serve(Config::default()) {
        eprintln!("cannot serve: {}", error);
        std::process::exit(1);
    }
}
```

**Research only.** Upstream Rattle is a research preview and asks that it not be used in production or on untrusted code. This server listens on 127.0.0.1 only. Use it on a trusted development machine. See [SECURITY.md](SECURITY.md).

## Why

Rattle's goal is software whose correctness rests on a small trusted base. This framework follows that in what it can already do:

- **Nothing unbounded.** Every buffer, count and wait has a limit with a safe default: the head, headers, body, chunk lines, trailers, query pairs, JSON depth, request time, idle time, workers and the accept queue.
- **Written not to panic.** In the dialect a panic aborts the process, so the parser and server are written so that no client input can reach an overflow, an out-of-bounds index or an `unwrap`. No proof covers that yet. Unit tests push 20,000 mutated requests through the parser, split into random pieces, and the socket tests fire mutated requests at the running server.
- **Strict parsing.** Ambiguous requests, the raw material of request smuggling, are refused, not guessed at.
- **Safe defaults.** Security headers, `HttpOnly` and `SameSite=Strict` cookies, `Host` checks against DNS rebinding, CORS off, local-only redirects and traversal-proof static files.
- **Honest limits.** [SECURITY.md](SECURITY.md) lists what is and isn't defended or proved.

## Features

- HTTP/1.0 and 1.1 with keep-alive, pipelining, chunked request bodies and `Expect: 100-continue`
- A router with `:params`, `*rest`, automatic HEAD, OPTIONS, 405 with `Allow`, and 501
- Request helpers for queries, forms, JSON, cookies and bearer tokens
- Response builders for text, HTML, JSON, bytes, redirects and errors
- A JSON parser and writer
- `before` and `after` hooks, CORS, static files with ETags
- A worker pool with a bounded queue, fair keep-alive and graceful shutdown
- `App::dispatch` to test an app without a network

The [guide](docs/GUIDE.md) covers all of it, and [examples/notes/main.rt](examples/notes/main.rt) is a complete example service: a notes API with token-protected writes.

## Performance

`scripts/bench` compares rattle-http with nginx, hyper, axum, Go's `net/http`, Node.js, the JDK's built-in server and Python's `http.server`, on the TechEmpower `/plaintext` and `/json` routes, with and without keep-alive and pipelining. See [the method and caveats](bench/README.md).

Results will be published after a run on a dedicated, otherwise idle machine. Runs so far shared a busy laptop, so their numbers aren't comparable enough to quote.

## Try it

You need x86-64 Linux, a [bootstrapped Rattle](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle#building-from-source), and Python 3 for the socket tests.

```sh
export RATTLE_ROOT=/path/to/rattle/rattle  # the folder with bootstrap.sh
scripts/build                 # unit tests through Rattle's harness, then build/server at -O3
python3 tests/test_server.py  # socket tests against build/server
build/server 8080             # prints a write token for the notes API
```

The compiler is `$RATTLE_ROOT/build/rattle`, or `RATTLE_COMPILER` if you set it. The first build compiles Rattle's standard library into `build/std/`, and later builds reuse it.

In another terminal:

```sh
curl http://127.0.0.1:8080/health
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     --data '{"text":"buy milk"}' http://127.0.0.1:8080/notes
curl 'http://127.0.0.1:8080/notes?q=milk'
```

`build/server [PORT] [--quiet] [--workers N] [--static FOLDER]` takes its token from `RATTLE_HTTP_TOKEN`, or makes one.

## Builds

Everything that runs in the server is Rattle: the framework is the crate `rattle_http` in [`src/`](src), in Rattle's Rust dialect, and the example service is the crate `notes` in [`examples/notes/`](examples/notes), which depends on it and on Rattle's standard library only. No foreign code is linked.

`scripts/build` uses Rattle's own steps: it builds the crate with its tests, links Rattle's test harness from `bazel/harness/plain.rt`, runs each test in its own process with `bazel/run_tests.sh`, and then builds the service at `-O3`. These builds pass `--unproved`, so no theorem covers them yet; the next section is about proofs.

## Proofs

The dialect gives every safe function a memory safety proof with no annotations, so a proved build of the service would get a verdict that it has no undefined behavior. That build needs Rattle's checked logic and the standard library's proofs, which Rattle's Bazel rules produce. It hasn't been run yet.

## Layout

| Path | Contents |
|---|---|
| [`src/`](src) | The crate `rattle_http`: `parse`, `router`, `request`, `response`, `json`, `app`, `server`, `config`, `cors`, `files`, `encoding`, `method` |
| [`examples/notes/main.rt`](examples/notes/main.rt) | The example service |
| [`tests/test_server.py`](tests/test_server.py) | Socket tests, Python standard library only |
| [`bench/`](bench) | The load generator, comparison servers and results |
| [`docs/GUIDE.md`](docs/GUIDE.md) | How to use the framework |

## Limits

No TLS, HTTP/2, WebSockets, compression or response streaming. Bodies are held in memory, up to 1 MiB by default. Each connection holds a worker thread, 256 by default, so many idle connections can crowd out new ones until they time out.

The thread per connection is deliberate. Rattle's library has epoll, but as raw system calls whose contracts each caller must prove, and with no supported way to get a socket's file descriptor. Blocking sockets, threads and locks are the part of the library that the dialect's own tests exercise and that a proved build can use without handwritten proofs. An event loop can come once the library offers one.

[MIT](LICENSE) · [OMNET Systems](https://github.com/omnet-systems) · [Rattle Migrate](https://github.com/omnet-systems/rattle-migrate)
