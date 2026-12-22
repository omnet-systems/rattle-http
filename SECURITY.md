# Security

**Research only.** [Rattle](https://github.com/anthropics/rattle) is a research preview, and upstream asks that neither Rattle nor AnTT be used for production or on untrusted code. This server inherits that. It binds 127.0.0.1 only, and nothing in this repository has been audited. Use it on a trusted development machine.

## What this server defends against

Within that scope, it treats every byte a client sends as hostile.

| Threat | Defense |
|---|---|
| Request smuggling | A request with both `Content-Length` and `Transfer-Encoding`, differing or malformed lengths, any coding but `chunked`, `Transfer-Encoding` in HTTP/1.0, folded header lines, whitespace before a colon, or a bare CR or LF is refused, and the connection is closed. |
| Resource exhaustion | The head, header count, decoded body, chunk lines, trailers, query pairs and JSON nesting are all bounded. A request has a total deadline once it starts, so a client that sends one byte at a time is cut off. A client that doesn't take its replies is cut off too, and the server reads no more from it meanwhile. The number of connections is bounded, and one more gets 503. |
| Response splitting | Header names must be tokens and values may not hold control characters. The server owns the framing headers and drops any a handler sets. |
| DNS rebinding | `Host` must name localhost, 127.0.0.1 or [::1], or a host the app adds. Other hosts get 421. |
| Path traversal | `.` and `..` segments are refused in any encoding. Static files refuse hidden names and check the resolved path against the canonical folder, so symbolic links can't lead out. |
| Cross-site reads | CORS is off by default. A wildcard origin never comes with credentials. `Cross-Origin-Resource-Policy: same-origin` is set by default. |
| Cross-site scripting and framing | JSON output escapes `<`, `>` and `&`, `escape_html` covers HTML, and default headers forbid sniffing, framing and, for non-HTML responses, any active content. |
| Cookie theft | Cookies start `HttpOnly` and `SameSite=Strict`. |
| Open redirects | `Response::redirect` only sends local paths. |
| Token guessing by timing | Bearer tokens are compared without an early exit. The example service generates a 128-bit token from `/dev/urandom` unless one is given. |
| Crashes from input | The request parser, the byte scans, percent decoding, path splitting, response encoding and JSON writing are proved never to panic on any input, and the whole service is proved free of undefined behavior (see the README's Proofs section). Unit tests also run 20,000 mutated requests through the parser, split into random pieces. The socket tests send 300 mutated requests to the running server, and pipeline valid ones cut at random places. |

## What it doesn't do

- **No TLS.** Traffic on loopback is plain text.
- **Safety, not correctness, is proved.** `scripts/prove` proves the service free of undefined behavior and the request path free of panics, but no contract says that the parser follows RFC 9112 or that routing is right. The tests, 49 unit tests through Rattle's harness and 19 socket tests, are the evidence for those. `scripts/build` makes an unproved build, for iterating; deploy `build/proved-server`.
- **Constant time is not proved.** Rattle can't state timing properties yet.
- **A panicking handler stops the server,** since a panic aborts in the dialect.
- **A slow handler holds up others.** Each event loop serves many connections on one thread. With `Engine::Threads` a slow handler holds up only its own connection, but at most `workers` connections are served at once, more are queued, then refused, and a client that holds a connection open costs a worker until its timeout.
- **Whole bodies in memory,** up to `max_body`, and static files up to 32 MiB.
- **No rate limiting.** Every client is on the same machine.

## Reporting

Open an issue at <https://github.com/omnet-systems/rattle-http/issues>. For anything sensitive, ask there for a private channel first.
