# Guide

This guide covers everything the `rattle_http` crate in [`src/`](../src) offers, by example. [`examples/notes/main.rt`](../examples/notes/main.rt) is a complete service that uses most of it.

## Contents

- [A first app](#a-first-app)
- [Routes](#routes)
- [Requests](#requests)
- [Responses](#responses)
- [JSON](#json)
- [Shared state](#shared-state)
- [Hooks: sign-in, headers, logging](#hooks)
- [Cookies](#cookies)
- [CORS](#cors)
- [Static files](#static-files)
- [Configuration](#configuration)
- [Testing without a network](#testing-without-a-network)
- [Running in the background](#running-in-the-background)
- [Rules for handlers](#rules-for-handlers)

## A first app

Your service is a crate that depends on `rattle_http` and `std`. Build it as `scripts/build` builds the example, with your crate in place of `notes=examples/notes/main.rt,core,std,rattle_http`.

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
    if let Err(error) = app.serve(Config::default().port(8080)) {
        eprintln!("cannot serve: {}", error);
        std::process::exit(1);
    }
}
```

`serve` prints `listening on http://127.0.0.1:8080` and blocks. The server only ever binds 127.0.0.1.

## Routes

`App` has `get`, `post`, `put`, `patch` and `delete`, plus `route(Method, ..)`. A pattern is a path whose segments are:

| Segment | Matches | Example |
|---|---|---|
| `text` | exactly that segment, after percent-decoding | `/notes` |
| `:name` | any one non-empty segment, available as `request.param("name")` | `/notes/:id` |
| `*name` | the rest of the path, possibly empty, only at the end | `/files/*path` |

A parameter is decoded, so it may hold any character but NUL, including `/` if the client sent `%2F`. Check a parameter before using it as a file name or an identifier.

When several patterns match, segments are compared from the left and literal text beats a parameter, which beats a rest. So `/notes/new` beats `/notes/:id`, which beats `/notes/*rest`.

The router answers on its own where it can:

- `HEAD` runs the `GET` handler and drops the body, keeping `Content-Length`.
- `OPTIONS` on a routed path answers 204 with `Allow`. `OPTIONS *` lists every method.
- A routed path with another method gets 405 with `Allow`.
- An unknown method such as `TRACE` gets 501.
- A path that doesn't decode, has a NUL, or has `.` or `..` segments (also as `%2e%2e`) gets 400.
- Anything else gets 404, or your `app.not_found(handler)`.

Registering a malformed pattern, or the same method and pattern twice, panics at startup.

## Requests

```rust
request.method              // Method::Get, ::Post, ...
request.path                // raw path, still percent-encoded: "/notes/a%20b"
request.param("id")         // route parameter, decoded: Some("a b")
request.query               // raw query: "q=milk&page=2"
request.query_param("q")    // decoded: Some("milk"); `+` is a space
request.query_pairs()       // every decoded pair, in order
request.header("x-thing")   // first value, any case
request.header_values("cookie")
request.content_type()      // "application/json", lowercase, no parameters
request.body                // Vec<u8>, with chunked framing removed
request.body_text()         // Some(&str) if UTF-8
request.json()              // Result<json::Value, Response>
request.form()              // Result<Vec<(String, String)>, Response>
request.cookie("session")
request.bearer_token()      // from `Authorization: Bearer ...`
request.require_bearer(&token)  // None if it matches, else a ready 401
request.peer                // Some(SocketAddr)
request.id                  // also sent back as X-Request-Id
```

`json()` and `form()` fail with a response you can return as is: 415 for the wrong `Content-Type`, and 400 for a body that isn't UTF-8 or doesn't parse, with the reason.

```rust
app.post("/notes", |request: &Request| {
    let body = match request.json() {
        Ok(body) => body,
        Err(response) => return response,
    };
    // ...
});
```

## Responses

```rust
Response::text(200, "plain text")
Response::html(200, "<h1>escaped with escape_html</h1>")
Response::json(200, &value)
Response::json_text(200, "{\"already\":\"json\"}")
Response::bytes(200, "image/png", bytes)
Response::no_content()                     // 204
Response::redirect(303, "/next")           // only local paths; others become "/"
Response::error(404, "no such note")       // {"error":"Not Found","detail":"no such note"}
    .with_header("Retry-After", "5")
    .with_cookie(&cookie)
```

The server adds `Content-Length`, `Connection`, `Date` and `X-Request-Id`, and drops any of those a handler sets, along with headers whose name or value could split the response. Unless a handler sets them, every response also gets:

| Header | Default |
|---|---|
| `X-Content-Type-Options` | `nosniff` |
| `X-Frame-Options` | `DENY` |
| `Referrer-Policy` | `no-referrer` |
| `Cross-Origin-Resource-Policy` | `same-origin` |
| `Content-Security-Policy` | `default-src 'none'; frame-ancestors 'none'`, or for HTML `default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'` |
| `Cache-Control` | `no-store` |

Set any of them yourself to override it, as in `.with_header("Cache-Control", "max-age=60")`. There is no `Server` header.

A status outside 200 to 599 is sent as 500, and 204 and 304 never carry a body.

## JSON

[`json.rt`](../src/json.rt) parses and writes RFC 8259 JSON. Objects keep their members in order.

```rust
use rattle_http::json::{self, Value};

let mut note = json::object().with("id", 7).with("tags", json::array());
note.insert("text", "buy milk");                 // replaces or appends
let text = note.get("text").and_then(|v: &Value| v.as_str());
let value = json::parse("{\"a\":[1,2.5,null]}")?; // Err has offset and message
let compact: String = value.to_json();
```

`Value` has `Null`, `Bool`, `Int(i64)`, `Float(f64)`, `String`, `Array` and `Object`, with `as_str`, `as_i64`, `as_f64`, `as_bool`, `as_array`, `as_object`, `get`, `at` and `is_null`. `with`, `insert` and `push` take anything that converts into a `Value`: numbers, `&str`, `String`, `bool`, `Vec<Value>` and `Option<T>`, where `None` becomes `null`.

The parser nests at most 64 deep, refuses lone surrogates and out-of-range numbers, and never panics. The writer escapes `<`, `>`, `&`, U+2028 and U+2029, so its output is safe inside an HTML `<script>` too. NaN and infinities are written as `null`.

## Shared state

Handlers run on many threads at once, so shared state goes in an `Arc<Mutex<..>>` that each handler captures:

```rust
use std::sync::{Arc, Mutex};

let counter = Arc::new(Mutex::new(0u64));
let count = counter.clone();
app.post("/count", move |_request: &Request| {
    let mut value = match count.lock() {
        Ok(value) => value,
        Err(_) => return Response::error(500, "unavailable"),
    };
    *value += 1;
    Response::json(200, &json::object().with("count", *value))
});
```

Keep lock sections short, and never hold a lock while doing I/O.

## Hooks

`before` hooks run in order before routing, and the first that returns a response answers the request. `after` hooks run on every response, including 404s and 405s.

```rust
let token = String::from("from-an-environment-variable");
app.before(move |request: &Request| {
    if request.path.starts_with("/admin") {
        return request.require_bearer(&token);
    }
    None
});
app.after(|request: &Request, response: &mut Response| {
    response.set_header("X-Handled-By", "rattle-http");
});
```

`require_bearer` compares tokens without stopping at the first differing byte. Rattle doesn't prove timing properties yet, so treat this as best effort.

## Cookies

```rust
use rattle_http::{Cookie, SameSite};

let session = Cookie::new("session", &id).max_age(3600);
Response::no_content().with_cookie(&session)
// session=...; Path=/; Max-Age=3600; HttpOnly; SameSite=Strict
```

Cookies start `HttpOnly`, `SameSite=Strict` and `Path=/`. Use `.secure()`, `.same_site(SameSite::Lax)`, `.path(..)` and `.readable_by_scripts()` to change that, and `Cookie::removal("session")` to delete one. `SameSite::None` turns on `Secure`. A cookie with characters that a cookie can't hold is dropped, not sent half-escaped.

## CORS

Off by default, so browsers on other origins can't read responses. To allow a front end on another port:

```rust
use rattle_http::Cors;

app.cors(
    Cors::new()
        .allow_origin("http://localhost:5173")
        .allow_headers("Content-Type, Authorization")
        .allow_credentials(),
);
```

Preflight requests from an allowed origin get 204 with the allowed methods and headers. Others get 403. `allow_any_origin()` sends `*` and never allows credentials, whatever else is set.

## Static files

```rust
app.files("/assets", "./public");
```

This serves `./public` under `/assets` for GET and HEAD, with `ETag`, `If-None-Match` and `Cache-Control: no-cache`, and `index.html` for folders. It refuses:

- `.` and `..` segments, in any encoding, with 400
- hidden files and folders, whose names start with `.`, with 404
- paths that leave the folder through a symbolic link, with 404, since each path is resolved and checked against the canonical folder
- files over 32 MiB, since each file is read whole

## Configuration

```rust
Config::default()
    .port(8080)                          // 0 picks a free port
    .loops(8)                            // event loops, each a thread; one per core by default
    .max_connections(10_000)             // open at once, over all loops
    .max_head(16 * 1024)                 // request line and headers
    .max_headers(100)
    .max_body(1024 * 1024)               // after chunked decoding
    .request_timeout(Duration::from_secs(10))  // whole request, once it starts
    .idle_timeout(Duration::from_secs(5))      // between kept-alive requests
    .write_timeout(Duration::from_secs(10))
    .max_requests_per_connection(10_000)
    .allow_host("myapp.localhost")       // in addition to localhost, 127.0.0.1, [::1]
    .access_log(true)
```

Requests over a limit are refused with 413, 431, 408 and the like, and the connection is closed. A connection beyond `max_connections` gets 503 with `Retry-After`.

By default a few event loops serve all connections, and a handler runs on its loop's thread. That is fastest for handlers that compute or look things up in memory. If yours block, on another service or a slow disk, give each connection a thread:

```rust
Config::default()
    .engine(Engine::Threads)
    .workers(256)                        // threads, and so open connections
    .backlog(1024)                       // accepted connections waiting for a worker
```

When every worker is busy and connections queue up, workers then close kept-alive connections after their current response so that queued clients get a turn. When the queue is full, new connections get 503.

The `Host` header has to name an allowed host. This stops DNS rebinding, where a web page on another site resolves its own name to 127.0.0.1 and talks to your local server. Requests for other hosts get 421.

## Testing without a network

`App::dispatch` answers a `Request` exactly as the server would, minus the wire encoding:

```rust
#[test]
fn says_hello() {
    let app = build_app();
    let mut request = Request::new(Method::Get, "/hello/r%C3%A4ttle")
        .with_header("Accept", "application/json");
    let response = app.dispatch(&mut request);
    assert!(response.status == 200);
}
```

The parser takes any `parse::Wire`, so its tests feed requests split at every byte boundary. See `parse.rt`'s tests.

## Running in the background

`app.bind(config)` starts serving and returns a `Running`, with `local_addr()`, `wait()` and `shutdown()`. `shutdown` stops accepting, closes idle connections, finishes the requests that are under way, and joins the threads. With `Engine::Threads`, a worker that is waiting on an idle kept-alive connection takes up to `idle_timeout` to notice.

## Rules for handlers

- **Don't panic.** In the Rattle dialect, overflow, a bad index or an `unwrap` on `None` panics, and a panic aborts the whole process. Return an error response instead.
- **Treat everything in a request as hostile,** including headers, the path and the body. Escape text for HTML with `escape_html`, and build JSON with `json::Value`, never by hand.
- **Don't block an event loop.** While a handler runs, its loop's other connections wait. Use `Engine::Threads` for handlers that block.
