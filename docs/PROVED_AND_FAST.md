# Proved and fast: an HTTP server in Rattle

rattle-http is an HTTP/1.1 server written in the Rust dialect of [Rattle](https://github.com/anthropics/rattle). Rattle proves it has no undefined behavior, and it proves the request parser never panics. On a laptop benchmark with 2 server CPUs it answers more requests than nginx, hyper, axum and Go's `net/http` in every scenario we ran, and with 4 in five of seven. This note covers what is proved, how we wrote code that is both provable and fast, and where the server is still weak.

## Why a panic matters

In the dialect, an out-of-bounds index or an arithmetic overflow panics, and a panic aborts the process. For a server, that means one bad request takes down every connection. Memory safety is not enough to prevent it: a parser can be perfectly memory-safe and still abort on the right bytes.

So we asked Rattle for two things:

1. **No undefined behavior anywhere.** The dialect proves this for every safe function, with no annotations.
2. **No panics on the request path.** The functions that read a client's bytes carry `#[never_panics]`, so they are proved to stay in bounds and never overflow, whatever the input. Those functions are the head parser, chunk sizes, `Content-Length`, percent decoding, path splitting, and the response and JSON writers.

`scripts/prove` drives Rattle's pipeline through logic, contracts, theorem, typing and verdict. It produces `build/proved-server`, compiled at `-O3 --whole-program` with profile guidance. It uses no axioms.

**Are the proofs real?** As a check, we added a deliberately false `#[never_panics]` contract, and the prover refused it. We also told `epoll_wait` that its buffer held 257 events where it holds 256, a mistake that lets the kernel write past the end, and the build failed.

**Did proving find anything?** It found two edge cases that tests had missed:
- `find_byte` could overflow computing `from + 16` for a `from` near `usize::MAX`.
- `trim_range` indexed past the slice for a `to` beyond its end.

The server's own calls never reached either one, but nothing showed that until the proof.

## Writing code the prover and the optimizer both like

A proof-friendly first version cost about 13% in throughput. The patterns below brought that down to 0–3%. Each one has an exhaustive test against the plain definition: every input up to a small size, and every split point for the incremental scanner.

### Scan in blocks, with the bound hoisted

Finding a byte goes 16 bytes at a time, with a branch-free OR over the block, which LLVM turns into vector compares. The bound is written so that nothing can overflow and the loop test stays simple:

```rust
#[never_panics]
pub fn find_byte(bytes: &[u8], from: usize, to: usize, target: u8) -> usize
    ensures { (result ≤ length bytes.now) × (result ≤ to) × ((from ≤ to) → (from ≤ length bytes.now) → (from ≤ result)) }
{
    let end = if to > bytes.len() { bytes.len() } else { to };
    let mut i = if from > end { end } else { from };
    let wide = end >= 16;
    let limit = if wide { end - 16 } else { 0 };
    while wide && i <= limit {
        let block = &bytes[i..i + 16];
        let mut hit = false;
        for byte in block.iter() {
            hit |= *byte == target;
        }
        if hit { break; }
        i += 16;
    }
    while i < end {
        if bytes[i] == target { return i; }
        i += 1;
    }
    end
}
```

The `ensures` clause is what lets callers slice with the result without a check. The loop invariants that prove it are in [`proofs/Invariants.antt`](../proofs/Invariants.antt), and they are three lines.

### Avoid loop-carried values

A check that line endings come as CR LF pairs is easy to write with a "previous byte" variable, but that variable carries from one iteration to the next and stops vectorization. At about 5 ns a byte, it was the slowest thing on the request path. Comparing each byte with its neighbour as one XOR removes the dependency:

```rust
bad |= is_stray(byte) | ((byte == b'\r') != (bytes[i + 1] == b'\n')) as u8;
```

That took the check on a typical head from about 2 µs to 90 ns. More than three independent accumulators had the same effect as a loop-carried value, so the OR-reductions keep to one or two.

### Use arithmetic the prover can bound

An addition like `size * 16 + digit` needs a nonlinear fact to prove it doesn't overflow. `size * 16` ends in four zero bits and a hex digit is below 16, so `|` computes the same value with nothing that can overflow:

```rust
if digits >= 15 || size > 0x0fff_ffff_ffff_ffff {
    return Err(ParseError::BodyTooLarge);
}
size = size * 16 | digit as usize;
```

The extra guard is never true for a valid request. It gives the prover a linear bound, so no nonlinear invariant is needed.

### Slice with `get`

`text.get(from..to)` is provably panic-free, and its check costs a compare or two. Writing small helpers like `text_of` and `push_run` with it kept every slice in the parser and JSON writer inside the proof, at no measurable cost.

## An event loop, proved

The server runs one epoll loop per core, in [`src/events.rt`](../src/events.rt). Rattle's `std::os::linux` has a safe function for each system call, whose contract says what the call asks of its buffers, and the sockets give their descriptors through `AsRawFd`. The prover checks every call against its contract with no proof by hand. One line is `unsafe`: it closes the epoll descriptor, which `std` has no owner for.

What made the loop fast:

- **Edge-triggered events.** In the level-triggered mode, `epoll_wait` checks each connection that it reported once more on the next call. Switching nearly halved p99 latency, from 266 to 152 µs with 64 connections, at a cost of about 1% in throughput. In exchange, the loop has to remember which connections may have unread input.
- **No timeouts on waits.** The clock thread wakes the loops ten times a second, if they have connections, so waits need no kernel timer.
- **Serving a new connection at once.** Its request has often arrived by the time it's accepted. With `Connection: close`, epoll then never hears of the connection. That gave 15 to 19% more new connections per second.
- **One parser, two engines.** The parser is a state machine that takes bytes as they come, so the event loop and the thread pool share it, and its proofs and tests.
- **Headers in one block.** A request keeps one copy of its head and the position of each header, not two strings for each.

## Then make the compiler work harder

- **`-O3 --whole-program`** lets Rattle inline across the crate and the standard library. That alone was worth about 40% on a browser-like request.
- **Profile-guided optimization**, using Rattle's own counting patch. [`bench/pgo/train.rt`](../bench/pgo/train.rt) runs typical requests, and the profile is written in two rounds, hot calls and then block counts. That added about 12%.
- **Do less per request.** The `Date` header is formatted once a second by a clock thread, request IDs come from a counter in each loop, and status lines and default headers are static strings.

Measured in-process, a browser-like request went from 3.5 µs to 0.58 µs. Over a socket, about four fifths of the server's time per request is now the kernel's, in three system calls.

## Results

These are requests per second, on an Intel Core 7 150U laptop, with the servers on 2 CPUs and the load generator on the other 10. Each number is the median of 5 rounds. The reports for [2](../bench/results/2026-12-22-1124.md) and [4](../bench/results/2026-12-22-1141.md) server CPUs have the rest.

| Scenario | rattle-http | nginx | hyper | axum | Go |
|---|---:|---:|---:|---:|---:|
| plaintext, 1 connection | **117,643** | 114,068 | 115,187 | 105,396 | 71,630 |
| plaintext, 16 connections | **437,297** | 349,415 | 399,812 | 355,869 | 178,917 |
| plaintext, 64 connections | **466,971** | 387,325 | 413,305 | 368,042 | 181,211 |
| plaintext, 256 connections | **439,620** | 384,916 | 395,657 | 347,062 | 166,149 |
| json, 64 connections | **437,730** | 368,416 | 382,450 | 336,926 | 168,551 |
| plaintext, 64 connections, pipelined ×16 | **2,250,487** | 473,353 | 557,090 | 24,796 | 199,216 |
| plaintext, a new connection each | **147,688** | 95,938 | 90,367 | 90,098 | 65,025 |

**Check who the limit is.** Our first published benchmark had rattle-http about level with nginx. It was wrong: the load generator ran a thread per connection, and from 16 connections up it was the bottleneck, while a server's threads could sit 40% idle. We rewrote it on epoll, and the differences between servers appeared.

## Where it is weak

- **One connection.** With 4 server CPUs, hyper and nginx are about 3% ahead, and with 2 all three are within 3% of each other.
- **Handlers that block.** A handler runs on its loop's thread, so one that waits holds up that loop's other connections. `Engine::Threads` gives each connection a thread instead, and is slower.
- **One machine.** Everything here was measured over loopback on one laptop.
- **Missing features.** There's no TLS, HTTP/2 or response streaming.
- **Correctness isn't proved.** The proofs cover safety, not conformance to RFC 9112; for that, the tests are the evidence.
- **Research only.** Rattle is a research preview, and so is this server. [SECURITY.md](../SECURITY.md) lists what is and isn't defended.
