# Rattle HTTP

A strict, fast HTTP/1.1 backend framework written in the Rust dialect of [Rattle](https://github.com/anthropics/rattle) and built by the Rattle compiler, with no dependencies beyond Rattle's standard library.

- **Proved:** Rattle proves the whole server free of undefined behavior, down to the buffers of its system calls, and proves that its request parser never panics, whatever bytes a client sends.
- **Fast:** with the servers on 2 CPUs of a laptop, it answers more requests per second than nginx, hyper, axum and Go in all seven scenarios of [our benchmark](#performance). With 4 CPUs it leads in five of the seven.
- **Small:** no dependencies, one `unsafe` line, which the proof covers, and 1.2 MiB of memory at the peak of the benchmark.

| Requests per second, 2 server CPUs | rattle-http | nginx | hyper | axum | Go |
|---|---:|---:|---:|---:|---:|
| plaintext, 1 connection | **117,643** | 114,068 | 115,187 | 105,396 | 71,630 |
| plaintext, 64 connections | **466,971** | 387,325 | 413,305 | 368,042 | 181,211 |
| plaintext, 64 connections, pipelined ×16 | **2,250,487** | 473,353 | 557,090 | 24,796 | 199,216 |
| plaintext, a new connection each | **147,688** | 95,938 | 90,367 | 90,098 | 65,025 |

[Proved and fast](docs/PROVED_AND_FAST.md) explains how, and [Performance](#performance) has the rest, with the cases where it doesn't lead.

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

- **Nothing unbounded.** Every buffer, count and wait has a limit with a safe default: the head, headers, body, chunk lines, trailers, query pairs, JSON depth, connections, request time, idle time and write time.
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
- An epoll event loop per core, with bounded connections and graceful shutdown, or a pool of threads for handlers that block
- `App::dispatch` to test an app without a network

The [guide](docs/GUIDE.md) covers all of it, and [examples/notes/main.rt](examples/notes/main.rt) is a complete example service: a notes API with token-protected writes.

## Performance

`scripts/bench` compares rattle-http with nginx, hyper, axum, Go's `net/http`, Node.js, the JDK's built-in server and Python's `http.server`, on the TechEmpower `/plaintext` and `/json` routes, with and without keep-alive and pipelining. See [the method and caveats](bench/README.md).

The latest run was on an Intel Core 7 150U laptop with no other workload, and gives the median of 5 rounds of 3 s. With the servers on 2 CPUs, where they rather than the load generator are the limit from 16 connections up ([full report](bench/results/2026-12-22-1124.md)):

| Requests per second | rattle-http | nginx | hyper | axum | Go | Node | Java | Python |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| plaintext, 1 connection | **117,643** | 114,068 | 115,187 | 105,396 | 71,630 | 80,399 | 34,555 | 29,212 |
| plaintext, 16 connections | **437,297** | 349,415 | 399,812 | 355,869 | 178,917 | 131,838 | 89,006 | 21,744 |
| plaintext, 64 connections | **466,971** | 387,325 | 413,305 | 368,042 | 181,211 | 128,335 | 121,535 | 21,178 |
| plaintext, 256 connections | **439,620** | 384,916 | 395,657 | 347,062 | 166,149 | 125,023 | 98,358 | 20,609 |
| json, 64 connections | **437,730** | 368,416 | 382,450 | 336,926 | 168,551 | 123,656 | 125,258 | 19,326 |
| plaintext, 64 connections, pipelined ×16 | **2,250,487** | 473,353 | 557,090 | 24,796 | 199,216 | 163,206 | 147,508 | 23,535 |
| plaintext, a new connection each | **147,688** | 95,938 | 90,367 | 90,098 | 65,025 | 31,297 | 20,262 | 6,158 |

| p99 latency, µs | rattle-http | nginx | hyper | axum | Go |
|---|---:|---:|---:|---:|---:|
| plaintext, 1 connection | 16 | 15 | **14** | 15 | 23 |
| plaintext, 16 connections | **46** | 86 | 62 | 70 | 252 |
| plaintext, 64 connections | **158** | 274 | 229 | 258 | 1,024 |
| plaintext, 256 connections | **631** | 729 | 983 | 1,130 | 3,670 |
| json, 64 connections | **164** | 278 | 250 | 287 | 1,163 |
| plaintext, 64 connections, pipelined ×16 | **500** | 4,522 | 2,752 | 42,992 | 15,466 |
| plaintext, a new connection each | **178** | 598 | 631 | 852 | 696 |

With the servers on 4 CPUs ([full report](bench/results/2026-12-22-1141.md)):

| Requests per second | rattle-http | nginx | hyper | axum | Go |
|---|---:|---:|---:|---:|---:|
| plaintext, 1 connection | 71,402 | 73,249 | **73,513** | 70,280 | 54,188 |
| plaintext, 16 connections | **780,622** | 628,645 | 658,757 | 585,896 | 337,090 |
| plaintext, 64 connections | **759,930** | 631,482 | 597,300 | 542,838 | 293,396 |
| plaintext, 256 connections | **790,009** | 652,145 | 632,599 | 560,332 | 268,184 |
| json, 64 connections | **757,369** | 630,986 | 579,465 | 515,161 | 270,983 |
| plaintext, 64 connections, pipelined ×16 | **3,740,385** | 795,126 | 943,293 | 24,814 | 334,492 |
| plaintext, a new connection each | 153,963 | 155,466 | 127,902 | **160,931** | 106,807 |

On 2 CPUs rattle-http answers the most requests in every scenario, though only just with one connection. On 4 it leads in five of the seven: hyper and nginx are about 3% ahead with one connection, and axum is 5% and nginx 1% ahead when every request opens a connection, where the load generator is the limit. Its p99 latency is the lowest or within 2 µs of it, except with 256 connections on 4 CPUs, where nginx has 487 µs and rattle-http 496. At its peak it used 1.2 MiB of memory.

These runs are of `build/server`. The proved build is as fast: 0.996 of its rate in an alternating comparison, which is within the noise.

## Try it

You need x86-64 Linux, a [bootstrapped Rattle](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle#building-from-source), and Python 3 for the socket tests.

```sh
export RATTLE_ROOT=/path/to/rattle/rattle  # the folder with bootstrap.sh
scripts/build                 # unit tests through Rattle's harness, then build/server at -O3
python3 tests/test_server.py  # socket tests against build/server
build/server 8080             # prints a write token for the notes API
```

The compiler is `$RATTLE_ROOT/build/rattle`, or `RATTLE_COMPILER` if you set it. The first build compiles Rattle's standard library into `build/std/`, and later builds reuse it.

`scripts/check-docs` checks the tables, links and counts in these documents against the benchmark's reports and the code.

In another terminal:

```sh
curl http://127.0.0.1:8080/health
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     --data '{"text":"buy milk"}' http://127.0.0.1:8080/notes
curl 'http://127.0.0.1:8080/notes?q=milk'
```

`build/server [PORT] [--quiet] [--loops N | --workers N] [--static FOLDER]` takes its token from `RATTLE_HTTP_TOKEN`, or makes one.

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
- **System calls get buffers of the size they are told.** The event loop calls epoll and the socket calls directly, and Rattle proves what each asks of its buffers. As a check, we told `epoll_wait` that its buffer held one event more than it does, and the build failed. The crate has one `unsafe` line, which closes an epoll descriptor, and the proof covers it too.
- **Contracts on the scans.** `find_byte` and `trim_range` have `ensures` clauses that bound their results, and [`proofs/Invariants.antt`](proofs/Invariants.antt) gives the loop invariants that prove them. The parser's own safety rests on those contracts.

Proving found two edge cases, both fixed: `find_byte` could overflow computing `from + 16` for a `from` near `usize::MAX`, and `trim_range` indexed past the slice for a `to` beyond its end. Neither could be reached from the server's own calls, but nothing showed that until the proof.

What isn't proved: that the parser follows RFC 9112, that the router picks the right handler, and that functions outside the list above never panic; for those, the tests are the evidence. Everything runs on Rattle's trusted base, which [its threat model](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/THREAT_MODEL.md) describes.

## Building with Bazel

The repository is also a Bazel module, `omnet_http`, for Rattle's own rules, which are in the same checkout of Rattle that `scripts/build` uses:

```sh
bazel build //... --override_module=rattle=$RATTLE_ROOT  # the crate and the example service, proved
bazel test //... --override_module=rattle=$RATTLE_ROOT   # the unit tests
```

This checks what `scripts/prove` does, and the unit tests' code as well, and fails where a proof does. `bazel-bin/examples/notes/notes` is the same program as `build/proved-server`, except for the source paths that a panic prints.

To use the framework in your own module, name it there, and say where Rattle is, since only your module can:

```python
# MODULE.bazel
bazel_dep(name = "omnet_http", version = "0.1.0")
bazel_dep(name = "rattle")
local_path_override(module_name = "rattle", path = "/path/to/rattle/rattle")
```

```python
# BUILD.bazel, for a program in src/main.rt
load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "hello",
    deps = ["@omnet_http//:rattle_http", "@rattle//library/std"],
)
```

Only the module has another name, because a registry of Rattle libraries already has a `rattle_http`. The crate doesn't, so programs still say `use rattle_http::...`. Bazel looks for `omnet_http` in your registries. To use a clone instead, add `local_path_override(module_name = "omnet_http", path = "/path/to/rattle-http")`.

## Layout

| Path | Contents |
|---|---|
| [`src/`](src) | The crate `rattle_http`: `parse`, `router`, `request`, `response`, `json`, `app`, `server`, `events`, `fields`, `config`, `cors`, `files`, `encoding`, `method` |
| [`examples/notes/main.rt`](examples/notes/main.rt) | The example service |
| [`bench/pgo/`](bench/pgo) | The training program and the profile that guides `-O3` |
| [`proofs/`](proofs) | Loop invariants and the default tactic for the proved build |
| [`tests/test_server.py`](tests/test_server.py) | Socket tests, Python standard library only |
| [`bench/`](bench) | The load generator, comparison servers and results |
| [`docs/GUIDE.md`](docs/GUIDE.md) | How to use the framework |
| [`docs/PROVED_AND_FAST.md`](docs/PROVED_AND_FAST.md) | What is proved, and how the code was made fast |
| `MODULE.bazel`, `BUILD.bazel` | The build [with Bazel](#building-with-bazel) |

## Limits

No TLS, HTTP/2, WebSockets, compression or response streaming. Bodies are held in memory, up to 1 MiB by default.

A handler runs on its event loop's thread, so one that blocks holds up that loop's other connections. `Config::engine(Engine::Threads)` gives each connection a thread instead.

[MIT](LICENSE) · [OMNET Systems](https://github.com/omnet-systems) · [Rattle Migrate](https://github.com/omnet-systems/rattle-migrate)
