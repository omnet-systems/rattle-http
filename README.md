# Rattle HTTP

A small backend starter for local experiments with [Rattle](https://github.com/anthropics/rattle).
The [transport](src/http.rt) accepts TCP connections on 127.0.0.1. The [example service](src/main.rt) handles routing and JSON responses. Both use the Rattle Rust dialect.

**Research only.** Upstream cautions against deploying Rattle or using it on untrusted code. Use a trusted development machine and local clients. Keep the listener off public networks.

## Try it

With Rust and Python 3 installed, run these commands from the checkout.

```sh
scripts/build rustc
python3 scripts/smoke.py
build/server 8080
```

In another terminal, try a health check and a POST.

```sh
curl http://127.0.0.1:8080/health
curl -H 'Content-Type: text/plain' --data 'hello' http://127.0.0.1:8080/echo
```

```json
{"status":"ok"}
{"length":5,"content_type":"text/plain","body":"hello"}
```

The compatibility build copies the sources into `build/` and strips the dialect attribute before invoking rustc. The local checks use that path for seven unit tests and sixteen real socket requests, including a 100 Continue exchange and a delimiter across read boundaries. It does not invoke Rattle or check proofs.

## Native Rattle build

Use x86-64 Linux and [bootstrap Rattle](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle#building-from-source) first. The root below is the folder containing `bootstrap.sh`. The script builds the standard library from source and passes `--unproved`. Native validation is pending.

```sh
export RATTLE_ROOT=/path/to/rattle/rattle
scripts/build native
python3 scripts/smoke.py
build/server 8080
```

## Add a route

Add a match arm above the fallback in `route` in [src/main.rt](src/main.rt).

```rust
"/greet" => match request.method {
    Method::Get | Method::Head => Response::text(200, "Hello!\n"),
    _ => method_not_allowed("GET, HEAD"),
},
```

Rebuild, restart and run `curl http://127.0.0.1:8080/greet`. To start another service, copy `src/http.rt` alongside your dialect entry point and pass your own `fn(&Request) -> Response` to `Server::serve`. Read the raw query via `request.query` and UTF-8 via `request.body_text()`. Use `json_string` to quote user text before inserting it into JSON.

## Protocol limits

One connection at a time, one HTTP/1.0 or HTTP/1.1 request per connection. GET and HEAD support /, /health and /echo. POST /echo requires Content-Length and UTF-8. Requests default to an 8 KiB head, 64 header fields, a 64 KiB body and a five-second timeout per socket operation. A slow client can block others. No TLS, authentication, chunked framing, keep-alive or URL decoding.

[MIT](LICENSE) · [OMNET Systems](https://github.com/omnet-systems) · [Rattle Migrate](https://github.com/omnet-systems/rattle-migrate)
