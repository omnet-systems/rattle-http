# Rattle HTTP

A strict, fast HTTP/1.1 backend framework written in the Rust dialect of [Rattle](https://github.com/anthropics/rattle), with no dependencies beyond Rattle's standard library.

```rust
#![dialect(Rust)]

mod http;

use http::json;
use http::{App, Config, Request, Response};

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

The [guide](docs/GUIDE.md) covers all of it, and [src/main.rt](src/main.rt) is a complete example service: a notes API with token-protected writes.

## Performance

`scripts/bench` compares rattle-http with nginx, hyper, axum, Go's `net/http`, Node.js, the JDK's built-in server and Python's `http.server`, on the TechEmpower `/plaintext` and `/json` routes, with and without keep-alive and pipelining. See [the method and caveats](bench/README.md).

Results will be published after a run on a dedicated, otherwise idle machine. Runs so far shared a busy laptop, so their numbers aren't comparable enough to quote.

## Try it

With Rust and Python 3 installed:

```sh
scripts/build                 # unit tests, then build/server
python3 tests/test_server.py  # socket tests against build/server
build/server 8080             # prints a write token for the notes API
```

In another terminal:

```sh
curl http://127.0.0.1:8080/health
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     --data '{"text":"buy milk"}' http://127.0.0.1:8080/notes
curl 'http://127.0.0.1:8080/notes?q=milk'
```

`build/server [PORT] [--quiet] [--workers N] [--static FOLDER]` takes its token from `RATTLE_HTTP_TOKEN`, or makes one.

## Builds

`scripts/build rustc`, the default, copies `src/` to `build/compat/`, renames `.rt` files to `.rs`, drops the dialect attribute and compiles with a stock rustc. It keeps the dialect's run-time rules: arithmetic overflow is checked, and a panic aborts. It doesn't run Rattle or check proofs.

`scripts/build native` compiles with the Rattle compiler, skipping proofs with `--unproved`. It needs x86-64 Linux and a [bootstrapped Rattle](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle#building-from-source):

```sh
export RATTLE_ROOT=/path/to/rattle/rattle
scripts/build native
python3 tests/test_server.py
```

The code only uses library items that exist in Rattle's standard library and that its dialect tests use, but the native build hasn't been run yet: our bootstrap is still in progress. Proving the parser's properties with contracts is the next step.

## Layout

| Path | Contents |
|---|---|
| [`src/http/`](src/http) | The framework: `parse`, `router`, `request`, `response`, `json`, `app`, `server`, `config`, `cors`, `files`, `encoding`, `method` |
| [`src/main.rt`](src/main.rt) | The example service |
| [`tests/test_server.py`](tests/test_server.py) | Socket tests, Python standard library only |
| [`bench/`](bench) | The load generator, comparison servers and results |
| [`docs/GUIDE.md`](docs/GUIDE.md) | How to use the framework |

## Limits

No TLS, HTTP/2, WebSockets, compression or response streaming. Bodies are held in memory, up to 1 MiB by default. Each connection holds a worker thread, 256 by default, so many idle connections can crowd out new ones until they time out.

The thread per connection is deliberate. Rattle's library has epoll, but as raw system calls whose contracts each caller must prove, and with no supported way to get a socket's file descriptor. Blocking sockets, threads and locks are the part of the library that the dialect's own tests exercise and that a proved build can use without handwritten proofs. An event loop can come once the library offers one.

[MIT](LICENSE) · [OMNET Systems](https://github.com/omnet-systems) · [Rattle Migrate](https://github.com/omnet-systems/rattle-migrate)
