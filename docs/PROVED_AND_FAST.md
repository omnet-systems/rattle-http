# Proved and fast: an HTTP server in Rattle

rattle-http is an HTTP/1.1 server written in the Rust dialect of [Rattle](https://github.com/anthropics/rattle). Rattle proves it has no undefined behavior, and it proves the request parser never panics. On a laptop benchmark it is ahead of hyper, axum and Go's `net/http` in every scenario we ran, ahead of nginx with one connection and with pipelining, and within 7% of it elsewhere. This note covers what is proved, how we wrote code that is both provable and fast, and where the server is still weak.

## Why a panic matters

In the dialect, an out-of-bounds index or an arithmetic overflow panics, and a panic aborts the process. For a server, that means one bad request takes down every connection. Memory safety is not enough to prevent it: a parser can be perfectly memory-safe and still abort on the right bytes.

So we asked Rattle for two things:

1. **No undefined behavior anywhere.** The dialect proves this for every safe function, with no annotations.
2. **No panics on the request path.** The functions that read a client's bytes carry `#[never_panics]`, so they are proved to stay in bounds and never overflow, whatever the input. Those functions are the head parser, chunk sizes, `Content-Length`, percent decoding, path splitting, and the response and JSON writers.

`scripts/prove` drives Rattle's pipeline through logic, contracts, theorem, typing and verdict. It produces `build/proved-server`, compiled at `-O3 --whole-program` with profile guidance. It uses no axioms.

**Are the proofs real?** As a check, we added a deliberately false `#[never_panics]` contract, and the prover refused it.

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

## Then make the compiler work harder

- **`-O3 --whole-program`** lets Rattle inline across the crate and the standard library. That alone was worth about 40% on a browser-like request.
- **Profile-guided optimization**, using Rattle's own counting patch. [`bench/pgo/train.rt`](../bench/pgo/train.rt) runs typical requests, and the profile is written in two rounds, hot calls and then block counts. That added about 12%.
- **Do less per request.** The `Date` header is formatted once a second by a clock thread, request IDs come from per-worker counters, and status lines and default headers are static strings.

Measured in-process, a browser-like request went from 3.5 µs to 0.67 µs.

## Results

These are requests per second, on an Intel Core 7 150U laptop. The servers ran on CPUs 0–5 and the load generator on 6–11. Each number is the median of 3 rounds. The full report is [bench/results/2026-12-21-2030.md](../bench/results/2026-12-21-2030.md).

| Scenario | rattle-http | nginx | hyper | axum | Go |
|---|---:|---:|---:|---:|---:|
| plaintext, 1 connection | **84,880** | 65,659 | 68,645 | 66,904 | 45,079 |
| plaintext, 64 connections | 326,534 | **341,454** | 289,437 | 277,729 | 243,638 |
| json, 64 connections | 319,435 | **341,158** | 283,987 | 274,036 | 230,195 |
| plaintext, pipelined ×16 | **824,375** | 698,144 | 732,126 | 24,746 | 349,688 |

## Where it is weak

- **Tail latency under many connections.** At 64 and 256 connections, p99 latency is 1.7 to 1.9 times hyper's. Each connection holds a thread, because Rattle's epoll is raw system calls whose contracts every caller must prove, and the library gives no supported way to get a socket's descriptor. An event loop can come once the library offers one.
- **Missing features.** There's no TLS, HTTP/2 or response streaming.
- **Correctness isn't proved.** The proofs cover safety, not conformance to RFC 9112; for that, the tests are the evidence.
- **Research only.** Rattle is a research preview, and so is this server. [SECURITY.md](../SECURITY.md) lists what is and isn't defended.
