# Benchmarks

`scripts/bench` compares rattle-http with other HTTP/1.1 servers on one machine, with one load generator. Every server answers the two TechEmpower routes:

- `GET /plaintext` → `Hello, World!` as `text/plain`
- `GET /json` → `{"message":"Hello, World!"}` as `application/json`, serialized on each request, except by nginx

Each run writes `bench/results/<date>.json`, the raw runs, and `bench/results/<date>.md`, a report. Publish only runs from a dedicated, otherwise idle machine.

## Servers

| Name | What runs | Source |
|---|---|---|
| rattle-http | `build/server` from this repository, built by Rattle at -O3 | [`src/`](../src) |
| rattle-http v0 | commit 066f470, before this rewrite, built by Rattle. It closes every connection and has no `/plaintext`, so it only runs the connection-per-request case, on `/health` | git history |
| nginx | `return 200` from its config, so no application code runs. Workers match the server CPUs | [`servers/nginx`](servers/nginx) |
| hyper | hyper 1.x `http1` server on tokio's multi-threaded runtime | [`servers/rust`](servers/rust) |
| axum | axum 0.8 on tokio | [`servers/rust`](servers/rust) |
| go net/http | Go's standard library | [`servers/go`](servers/go) |
| node http | Node.js `http`, one process | [`servers/node`](servers/node) |
| java httpserver | the JDK's `com.sun.net.httpserver` on virtual threads, with `sun.net.httpserver.nodelay=true` | [`servers/java`](servers/java) |
| python http.server | `ThreadingHTTPServer` with Nagle off | [`servers/python`](servers/python) |

Missing tools are skipped. Point `NGINX` at an nginx binary and `GOROOT` at a Go installation if they aren't installed. On Ubuntu, both can be unpacked without root:

```sh
mkdir -p /tmp/rattle-bench-pkgs && cd /tmp/rattle-bench-pkgs
apt-get download nginx golang-1.26-go golang-1.26-src
for d in *.deb; do dpkg -x "$d" root; done
```

`scripts/bench` looks in `/tmp/rattle-bench-pkgs/root` by default.

## Method

- **Load generator**: [`loadgen.rs`](loadgen.rs), a closed loop with one thread per connection and no dependencies. Each connection sends a request, or a batch of 16 when pipelining, and waits for every response before sending more. Latency runs from the write of a request's batch to the end of its response, into a log-linear histogram with about 1.6% resolution. Only status 200 counts as success, and a server's `Connection: close` is honored.
- **Scenarios**: `/plaintext` with 1, 16, 64 and 256 kept-alive connections, `/json` with 64, `/plaintext` with 64 connections pipelining 16 requests each, and `/plaintext` with 16 clients opening a new connection for every request.
- **Isolation**: the server runs on CPUs 0-5 and the load generator on 6-11, through `taskset`. Set `BENCH_SERVER_CPUS` and `BENCH_CLIENT_CPUS` to change that.
- **Repetition**: each round starts every server fresh, in a new random order, and runs every scenario against it after 2 s of warmup. The report gives the median of the rounds.
- **Memory**: peak resident memory of the server's processes at the end of a round.

## Caveats

- **One machine.** The client and server share caches, memory bandwidth and the kernel's loopback path. Absolute numbers say little about other hardware. The ranking is more meaningful.
- **Noise.** Each report gives the load average at the end of the run. Other work on the machine skews results, so benchmark on an otherwise idle machine.
- **Not the same work.** rattle-http sends six security headers, `Date` and `X-Request-Id` on every response, a 376-byte response head for `/plaintext` where hyper sends 136. nginx runs no application code at all. Go, Node and Java add `Date`.
- **rattle-http's build.** rattle-http and its first version are built by Rattle at -O3 with `--unproved`, so set `RATTLE_ROOT` as for `scripts/build`.
- **axum and pipelining.** axum runs on hyper but served about 25,000 pipelined requests per second where hyper served over 600,000. We haven't found out why, and report the number as measured, with axum's default `axum::serve`.
- **Thread per connection.** rattle-http serves up to `workers` connections at once, 256 by default. Beyond that it queues connections and closes kept-alive ones for fairness, so many more connections than workers would cost it more than the event-driven servers.

## Running

```sh
scripts/bench                  # 3 rounds of 8 s, about 25 minutes
scripts/bench --quick          # 1 round of 3 s
scripts/bench --only rattle-http,hyper,nginx
build/bench/loadgen 127.0.0.1:8080 /json --connections 64 --duration 10
```

## Microbenchmark

`scripts/micro [ROUNDS]` builds [`micro/main.rt`](micro/main.rt) with Rattle and times the server's own work per request on one CPU, without the network: parsing a request from memory, dispatching it and encoding the response, for a small request and a browser-like one with seven headers. It disturbs the machine far less than the full run, so it suits checking a change, but it leaves out the system calls, which cost more than all three. Each phase includes one clock read, about 45 ns.

## Profile-guided optimization

`scripts/build`, `scripts/prove` and `scripts/micro` pass `--profile bench/pgo/profile.txt`, which tells Rattle's `-O3` which calls to inline and which blocks are hot. In the microbenchmark it makes the server's work per request about 12% faster.

Rattle's compiler has no counting mode, so remaking the profile takes a counting compiler, built as Rattle's `tools/profile/README.md` describes: apply `tools/profile/counting.patch` to a copy of Rattle's tree and run `tools/profile/build.sh` there, in a sandbox. Then

```sh
RATTLE_ROOT=... COUNTING=/copy/build/counting/rattle RUN_UNDER=SANDBOX scripts/pgo
```

builds [`pgo/train.rt`](pgo/train.rt) with it, runs typical requests in process and a few seconds of pipelined keep-alive traffic on loopback, and writes the profile in two rounds, as Rattle does for its own: the hottest calls first, then the counts of each function's blocks, taken with those calls inlined. [`pgo/base`](pgo/base) is the patch's counting module, which the counting compiler's link needs in the program; only the training program links it. Remake the profile when the hot path changes much; a stale one costs a little speed and nothing else.
