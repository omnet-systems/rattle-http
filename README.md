# Rattle HTTP

A strict, fast HTTP/1.1 backend framework written in the Rust dialect of [Rattle](https://github.com/anthropics/rattle) and built by the Rattle compiler, with no dependencies beyond Rattle's standard library.

- **Proved:** Rattle proves the whole server free of undefined behavior, and proves its request parser never panics, whatever bytes a client sends.
- **Fast:** it leads hyper, axum and Go in every scenario of [our benchmark](#performance), and beats nginx with one connection and with pipelining.
- **Write-up:** [Proved and fast](docs/PROVED_AND_FAST.md) explains how the code was made both provable and fast.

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
- **Proved.** `scripts/prove` gets a verdict from Rattle for the whole service: it has no undefined behavior. On top of that, the request parser and the code around it are proved never to panic, which in the dialect would abort the process, whatever bytes a client sends. See [Proofs](#proofs).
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

The latest run, on an Intel Core 7 150U laptop with no other workload (servers on CPUs 0-5, load generator on 6-11, median of 3 rounds of 8 s). The full report, with latencies, errors and memory, is [bench/results/2026-12-21-2030.md](bench/results/2026-12-21-2030.md). The load average in the report counts the benchmark's own threads: up to 256 client threads, and as many server threads.

| Requests per second | rattle-http | nginx | hyper | axum | Go | Node | Java | Python |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| plaintext, 1 connection | **84,880** | 65,659 | 68,645 | 66,904 | 45,079 | 59,424 | 40,334 | 25,937 |
| plaintext, 16 connections | 372,967 | **383,896** | 325,581 | 310,789 | 282,606 | 125,554 | 208,681 | 9,660 |
| plaintext, 64 connections | 326,534 | **341,454** | 289,437 | 277,729 | 243,638 | 125,334 | 195,093 | 9,028 |
| plaintext, 256 connections | 247,216 | **252,268** | 214,468 | 204,519 | 189,332 | 84,766 | 143,611 | 8,332 |
| json, 64 connections | 319,435 | **341,158** | 283,987 | 274,036 | 230,195 | 120,938 | 196,391 | 8,293 |
| plaintext, 64 connections, pipelined ×16 | **824,375** | 698,144 | 732,126 | 24,746 | 349,688 | 168,305 | 212,960 | 10,356 |
| plaintext, a new connection each | 97,006 | **97,220** | 83,002 | 91,076 | 81,304 | 44,657 | 24,724 | 3,773 |

rattle-http leads with one connection and with pipelining, is within 5% of nginx elsewhere (within 7% on `/json`), and is ahead of hyper, axum and Go in every scenario. Its weak spot is tail latency under many connections: at 64 and 256 connections its p99 is about 1.7 to 1.9 times hyper's, the cost of a thread per connection (see [Limits](#limits)). It used 22 MiB at peak, against 9 for hyper and 36 for nginx.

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

`scripts/build` uses Rattle's own steps: it builds the crate with its tests, links Rattle's test harness from `bazel/harness/plain.rt`, runs each test in its own process with `bazel/run_tests.sh`, and then builds the service at `-O3 --whole-program` into `build/server`, guided by the profile in [`bench/pgo/profile.txt`](bench/pgo/profile.txt). It passes `--unproved`, which is fast for iterating. `scripts/prove` makes the proved build, `build/proved-server`, from the same source.

## Proofs

```sh
RATTLE_ROOT=/path/to/rattle scripts/prove
```

`scripts/prove` runs the steps that Rattle's Bazel rules run, without Bazel. It checks Rattle's logic, proves each crate of the standard library, proves `rattle_http` and the example service, and asks for a verdict, which links the theorems and compiles the proved code at `-O3 --whole-program` into `build/proved-server`. The first run takes about 20 minutes on 8 threads; after that, only what changed is proved again, which for an edit to this crate takes about a minute. It uses no axioms.

What the verdict proves:

- **No undefined behavior anywhere in the service.** The dialect gives every safe function a memory safety proof with no annotations: no use after free, no out-of-bounds access, no data race.
- **The request path never panics.** These functions are `#[never_panics]`, so whatever the input, every index is in bounds and no arithmetic overflows: `parse_head`, `scan_head`, `find_head_end`, `parse_chunk_size`, `parse_length`, the byte scans and character classes in `encoding`, `percent_decode`, the router's path splitting, `Response::encode_into` and the JSON string and number writers.
- **Contracts on the scans.** `find_byte` and `trim_range` have `ensures` clauses that bound their results, and [`proofs/Invariants.antt`](proofs/Invariants.antt) gives the loop invariants that prove them. The parser's own safety rests on those contracts.

Proving found two edge cases, both fixed: `find_byte` could overflow computing `from + 16` for a `from` near `usize::MAX`, and `trim_range` indexed past the slice for a `to` beyond its end. Neither could be reached from the server's own calls, but nothing showed that until the proof.

What isn't proved: that the parser follows RFC 9112, that the router picks the right handler, and that functions outside the list above never panic; for those, the tests are the evidence. Everything runs on Rattle's trusted base, which [its threat model](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/THREAT_MODEL.md) describes.

## Layout

| Path | Contents |
|---|---|
| [`src/`](src) | The crate `rattle_http`: `parse`, `router`, `request`, `response`, `json`, `app`, `server`, `config`, `cors`, `files`, `encoding`, `method` |
| [`examples/notes/main.rt`](examples/notes/main.rt) | The example service |
| [`bench/pgo/`](bench/pgo) | The training program and the profile that guides `-O3` |
| [`proofs/`](proofs) | Loop invariants and the default tactic for the proved build |
| [`tests/test_server.py`](tests/test_server.py) | Socket tests, Python standard library only |
| [`bench/`](bench) | The load generator, comparison servers and results |
| [`docs/GUIDE.md`](docs/GUIDE.md) | How to use the framework |
| [`docs/PROVED_AND_FAST.md`](docs/PROVED_AND_FAST.md) | What is proved, and how the code was made fast |

## Limits

No TLS, HTTP/2, WebSockets, compression or response streaming. Bodies are held in memory, up to 1 MiB by default. Each connection holds a worker thread, 256 by default, so many idle connections can crowd out new ones until they time out.

The thread per connection is deliberate. Rattle's library has epoll, but as raw system calls whose contracts each caller must prove, and with no supported way to get a socket's file descriptor. Blocking sockets, threads and locks are the part of the library that the dialect's own tests exercise and that a proved build can use without handwritten proofs. An event loop can come once the library offers one.

[MIT](LICENSE) · [OMNET Systems](https://github.com/omnet-systems) · [Rattle Migrate](https://github.com/omnet-systems/rattle-migrate)
