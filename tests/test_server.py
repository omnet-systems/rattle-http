"""Socket tests against build/server. Uses only the Python standard library.

Run with `python3 tests/test_server.py`. Each test opens real connections to
one server on an OS-assigned loopback port.
"""

import json
import os
import random
import resource
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from select import select

ROOT = Path(__file__).resolve().parents[1]
SERVER = Path(os.environ.get("RATTLE_HTTP_SERVER", ROOT / "build/server"))
TOKEN = "test-token-0123456789"


class Reply:
    def __init__(self, status, headers, body, raw_head):
        self.status = status
        self.headers = headers
        self.body = body
        self.raw_head = raw_head

    def json(self):
        return json.loads(self.body)

    def header(self, name):
        return self.headers.get(name.lower())


def read_reply(stream, head_request=False):
    """Reads one response from a buffered socket file."""
    line = stream.readline()
    if not line:
        return None
    raw_head = line
    status = int(line.split()[1])
    headers = {}
    while True:
        line = stream.readline()
        raw_head += line
        if line in (b"\r\n", b""):
            break
        name, value = line.decode().split(":", 1)
        headers[name.strip().lower()] = value.strip()
    length = int(headers.get("content-length", "0"))
    body = b"" if head_request or status in (204, 304) else stream.read(length)
    return Reply(status, headers, body, raw_head)


class Client:
    def __init__(self, port):
        self.port = port

    def connect(self, timeout=5):
        return socket.create_connection(("127.0.0.1", self.port), timeout=timeout)

    def exchange(self, data, head_request=False):
        """Sends raw bytes on a fresh connection and reads one response."""
        with self.connect() as s:
            s.sendall(data)
            with s.makefile("rb") as stream:
                return read_reply(stream, head_request)

    def request(self, method, path, body=None, headers=None):
        lines = [f"{method} {path} HTTP/1.1", "Host: localhost", "Connection: close"]
        for name, value in (headers or {}).items():
            lines.append(f"{name}: {value}")
        payload = b""
        if body is not None:
            payload = body if isinstance(body, bytes) else json.dumps(body).encode()
            lines.append(f"Content-Length: {len(payload)}")
            if not isinstance(body, bytes):
                lines.append("Content-Type: application/json")
        data = ("\r\n".join(lines) + "\r\n\r\n").encode() + payload
        return self.exchange(data, head_request=method == "HEAD")

    def closed_after(self, data, timeout=3):
        """Sends raw bytes and returns (first reply, whether the server then closed)."""
        with self.connect(timeout) as s:
            s.sendall(data)
            with s.makefile("rb") as stream:
                reply = read_reply(stream)
                try:
                    rest = stream.read()
                except (ConnectionResetError, socket.timeout):
                    rest = b""
                return reply, rest == b""


TESTS = []


def test(function):
    TESTS.append(function)
    return function


@test
def health_and_head(c):
    reply = c.request("GET", "/health")
    assert reply.status == 200 and reply.json() == {"status": "ok"}
    head = c.request("HEAD", "/health")
    assert head.status == 200 and head.body == b""
    assert head.header("content-length") == reply.header("content-length")


@test
def security_headers(c):
    reply = c.request("GET", "/json")
    assert reply.json() == {"message": "Hello, World!"}
    assert reply.header("x-content-type-options") == "nosniff"
    assert reply.header("x-frame-options") == "DENY"
    assert reply.header("content-security-policy").startswith("default-src 'none'")
    assert reply.header("cache-control") == "no-store"
    assert reply.header("referrer-policy") == "no-referrer"
    assert reply.header("date").endswith(" GMT")
    assert int(reply.header("x-request-id")) > 0
    assert "server" not in reply.headers


@test
def keep_alive_and_pipelining(c):
    with c.connect() as s, s.makefile("rb") as stream:
        for i in range(50):
            s.sendall(f"GET /hello/n{i} HTTP/1.1\r\nHost: localhost\r\n\r\n".encode())
            reply = read_reply(stream)
            assert reply.status == 200 and reply.json() == {"hello": f"n{i}"}
            assert reply.header("connection") is None
        # Pipelined: ten requests in one write, answered in order.
        batch = b"".join(
            f"GET /hello/p{i} HTTP/1.1\r\nHost: localhost\r\n\r\n".encode() for i in range(10)
        )
        s.sendall(batch + b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        for i in range(10):
            assert read_reply(stream).json() == {"hello": f"p{i}"}
        last = read_reply(stream)
        assert last.header("connection") == "close"
        assert stream.read() == b""


@test
def partial_next_request_doesnt_hold_reply(c):
    # A reply held back for batching must still go out when the server has
    # to wait for the rest of the next request.
    with c.connect() as s, s.makefile("rb") as stream:
        s.sendall(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\nGET /hea")
        started = time.monotonic()
        assert read_reply(stream).status == 200
        assert time.monotonic() - started < 1
        s.sendall(b"lth HTTP/1.1\r\nHost: localhost\r\n\r\n")
        assert read_reply(stream).status == 200


@test
def http_10(c):
    reply, closed = c.closed_after(b"GET /health HTTP/1.0\r\n\r\n")
    assert reply.status == 200 and closed and reply.header("connection") == "close"
    with c.connect() as s, s.makefile("rb") as stream:
        s.sendall(b"GET /health HTTP/1.0\r\nConnection: keep-alive\r\n\r\n")
        assert read_reply(stream).header("connection") == "keep-alive"
        s.sendall(b"GET /health HTTP/1.0\r\n\r\n")
        assert read_reply(stream).status == 200


@test
def echo_bodies(c):
    data = ('a"\n☀<' * 500).encode()
    reply = c.request("POST", "/echo", data, {"Content-Type": "text/plain"})
    assert reply.json() == {"length": len(data), "content_type": "text/plain", "body": data.decode()}
    query = c.request("GET", "/echo?x=1&y=a+b%21")
    assert query.json() == {"query": "x=1&y=a+b%21", "pairs": {"x": "1", "y": "a b!"}}
    chunked = (
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n"
        b"5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\nX-Trailer: t\r\n\r\n"
    )
    assert c.exchange(chunked).json()["body"] == "hello world"
    assert c.request("POST", "/echo", b"\xff\xfe").status == 415


@test
def expect_continue(c):
    with c.connect() as s, s.makefile("rb") as stream:
        s.sendall(
            b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n"
            b"Expect: 100-continue\r\n\r\n"
        )
        assert stream.readline() == b"HTTP/1.1 100 Continue\r\n"
        assert stream.readline() == b"\r\n"
        s.sendall(b"test")
        assert read_reply(stream).json()["body"] == "test"


@test
def refuses_malformed_requests(c):
    post = b"POST /echo HTTP/1.1\r\nHost: localhost\r\n"
    cases = [
        (b"GET / HTTP/1.1\r\n\r\n", 400),  # no Host
        (b"GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n", 400),
        (b"GET / HTTP/2.0\r\nHost: a\r\n\r\n", 505),
        (b"GET  / HTTP/1.1\r\nHost: a\r\n\r\n", 400),
        (b"GET / HTTP/1.1\r\nHost: localhost\r\nBad Header: x\r\n\r\n", 400),
        (b"GET / HTTP/1.1\r\nHost: localhost\r\nX: a\r\n folded\r\n\r\n", 400),
        (b"GET / HTTP/1.1\nHost: localhost\n\n", 400),
        (b"GET /\x01 HTTP/1.1\r\nHost: localhost\r\n\r\n", 400),
        (b"GET http://localhost/ HTTP/1.1\r\nHost: localhost\r\n\r\n", 400),
        (post + b"Content-Length: 0\r\nContent-Length: 1\r\n\r\n", 400),
        (post + b"Content-Length: +1\r\n\r\nx", 400),
        (post + b"Content-Length: 2000000\r\n\r\n", 413),
        (post + b"\r\n", 411),
        (post + b"Transfer-Encoding: gzip\r\n\r\n", 501),
        (post + b"Transfer-Encoding: chunked\r\n\r\nzz\r\n", 400),
        (post + b"Expect: tea\r\nContent-Length: 0\r\n\r\n", 417),
        (post + b"X: a\r\n" * 101 + b"\r\n", 431),
        (b"GET /" + b"a" * 20000 + b" HTTP/1.1\r\nHost: localhost\r\n\r\n", 431),
    ]
    for data, status in cases:
        reply, closed = c.closed_after(data)
        assert reply is not None, data
        assert reply.status == status, (data[:80], reply.status, status)
        assert closed, data[:80]
        assert reply.header("connection") == "close"
    # A well-formed request with an unknown method is answered, and the
    # connection stays usable.
    with c.connect() as s, s.makefile("rb") as stream:
        s.sendall(b"BREW /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        assert read_reply(stream).status == 501
        s.sendall(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        assert read_reply(stream).status == 200


@test
def refuses_smuggling(c):
    # Both framings: refused, and the connection closes, so nothing that
    # follows can be read as a second request.
    smuggle = (
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n"
        b"Transfer-Encoding: chunked\r\n\r\n0\r\n\r\nGET /notes HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )
    reply, closed = c.closed_after(smuggle)
    assert reply.status == 400 and closed
    for data in [
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding : chunked\r\n\r\n0\r\n\r\n",
        b"POST /echo HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked, identity\r\n\r\n0\r\n\r\n",
    ]:
        reply, closed = c.closed_after(data)
        assert reply.status in (400, 501) and closed, data


@test
def checks_host(c):
    assert c.request("GET", "/health").status == 200  # Host: localhost
    reply, closed = c.closed_after(b"GET /health HTTP/1.1\r\nHost: evil.example\r\n\r\n")
    assert reply.status == 421 and closed
    reply = c.exchange(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1:9\r\nConnection: close\r\n\r\n")
    assert reply.status == 200


@test
def routing_errors(c):
    assert c.request("GET", "/missing").status == 404
    wrong = c.request("DELETE", "/health")
    assert wrong.status == 405 and wrong.header("allow") == "GET, HEAD, OPTIONS"
    options = c.request("OPTIONS", "/notes/1")
    assert options.status == 204 and "DELETE" in options.header("allow")
    assert c.request("GET", "/hello/%2e%2e").status == 400
    assert c.request("GET", "/hello/%zz").status == 400
    assert c.request("GET", "/hello/a%2Fb").json() == {"hello": "a/b"}


@test
def notes_api(c):
    auth = {"Authorization": f"Bearer {TOKEN}"}
    assert c.request("POST", "/notes", {"text": "x"}).status == 401
    assert c.request("POST", "/notes", {"text": "x"}, {"Authorization": "Bearer wrong"}).status == 401
    created = c.request("POST", "/notes", {"text": "buy <milk>"}, auth)
    assert created.status == 201
    note = created.json()
    assert created.header("location") == f"/notes/{note['id']}"
    assert b"\\u003cmilk\\u003e" in created.body
    assert c.request("GET", f"/notes/{note['id']}").json()["text"] == "buy <milk>"
    assert c.request("PUT", f"/notes/{note['id']}", {"text": "buy oats"}, auth).status == 200
    assert c.request("GET", "/notes?q=oats").json()["notes"][0]["id"] == note["id"]
    assert c.request("POST", "/notes", {"nope": 1}, auth).status == 422
    bad = c.request("POST", "/notes", b"{oops", {**auth, "Content-Type": "application/json"})
    assert bad.status == 400 and "invalid JSON" in bad.json()["detail"]
    assert c.request("POST", "/notes", b"{}", {**auth, "Content-Type": "text/plain"}).status == 415
    assert c.request("DELETE", f"/notes/{note['id']}", headers=auth).status == 204
    assert c.request("GET", f"/notes/{note['id']}").status == 404


@test
def static_files(c):
    folder = Path(os.environ["STATIC_DIR"])
    page = c.request("GET", "/static/")
    assert page.status == 200 and page.body == b"<h1>home</h1>"
    assert page.header("content-type") == "text/html; charset=utf-8"
    assert page.header("content-security-policy").startswith("default-src 'self'")
    style = c.request("GET", "/static/css/site.css")
    assert style.status == 200 and style.header("content-type") == "text/css; charset=utf-8"
    tag = style.header("etag")
    cached = c.request("GET", "/static/css/site.css", headers={"If-None-Match": tag})
    assert cached.status == 304 and cached.body == b""
    for path in [
        "/static/../secret.txt",
        "/static/%2e%2e/secret.txt",
        "/static/css/..%2f..%2fsecret.txt",
        "/static/.hidden",
        "/static/escape/secret.txt",
        "/static/missing.txt",
        "/static/css%5c..%5c..%5csecret.txt",
    ]:
        reply = c.request("GET", path)
        assert reply.status in (400, 404), (path, reply.status)
        assert b"top secret" not in reply.body
    assert (folder.parent / "secret.txt").read_text() == "top secret"


@test
def concurrent_clients(c):
    errors = []

    def worker(n):
        try:
            with c.connect() as s, s.makefile("rb") as stream:
                for i in range(20):
                    s.sendall(f"GET /hello/c{n}-{i} HTTP/1.1\r\nHost: localhost\r\n\r\n".encode())
                    reply = read_reply(stream)
                    if reply is None:
                        # The server closed a kept-alive connection to be
                        # fair to waiting clients; reconnect.
                        return worker_rest(n, i)
                    assert reply.json() == {"hello": f"c{n}-{i}"}
                    if reply.header("connection") == "close":
                        return worker_rest(n, i + 1)
        except Exception as error:  # noqa: BLE001
            errors.append(repr(error))

    def worker_rest(n, start):
        for i in range(start, 20):
            reply = c.request("GET", f"/hello/c{n}-{i}")
            assert reply.json() == {"hello": f"c{n}-{i}"}, reply.status

    threads = [threading.Thread(target=worker, args=(n,)) for n in range(64)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors, errors[:3]


@test
def slow_clients_dont_block_others(c):
    slow = []
    for _ in range(4):
        s = c.connect()
        s.sendall(b"GET /health HTTP/1.1\r\nHo")
        slow.append(s)
    started = time.monotonic()
    assert c.request("GET", "/health").status == 200
    assert time.monotonic() - started < 1
    for s in slow:
        s.close()


@test
def survives_garbage(c):
    rng = random.Random(1234)
    seeds = [
        b"GET /hello/x?y=z HTTP/1.1\r\nHost: localhost\r\n\r\n",
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello",
        b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    ]
    alphabet = b"\r\n :;0123456789abcdef%/?\t\x00\x7f\xff"
    for _ in range(300):
        data = bytearray(rng.choice(seeds))
        for _ in range(rng.randint(1, 8)):
            at = rng.randrange(len(data) + 1)
            choice = rng.randrange(3)
            if choice == 0:
                data.insert(at, rng.choice(alphabet))
            elif choice == 1 and at < len(data):
                del data[at]
            elif at < len(data):
                data[at] = rng.choice(alphabet)
        try:
            with c.connect(timeout=2) as s:
                s.sendall(bytes(data))
                s.shutdown(socket.SHUT_WR)
                s.recv(65536)
        except OSError:
            pass
    assert c.request("GET", "/health").status == 200


@test
def any_split_gives_the_same_replies(c):
    # Pipelined requests of every framing, cut at random places with pauses,
    # so that the server sees each partial state.
    errors = []

    def client(seed):
        rng = random.Random(seed)
        try:
            expected, data = [], b""
            for i in range(30):
                body = bytes(rng.choices(b"abc \n", k=rng.choice([0, 1, 5, 300, 20000])))
                want = {"length": len(body), "body": body.decode()}
                head = b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/plain\r\n"
                kind = rng.randrange(3)
                if kind == 0:
                    data += f"\r\nGET /hello/s{seed}-{i} HTTP/1.1\r\nHost: localhost\r\n\r\n".encode()
                    expected.append({"hello": f"s{seed}-{i}"})
                    continue
                if kind == 1:
                    data += head + f"Content-Length: {len(body)}\r\n\r\n".encode() + body
                else:
                    data += head + b"Transfer-Encoding: chunked\r\n\r\n"
                    at = 0
                    while at < len(body):
                        piece = body[at : at + rng.randint(1, 9000)]
                        data += f"{len(piece):x};n=v\r\n".encode() + piece + b"\r\n"
                        at += len(piece)
                    data += b"0\r\nX-T: 1\r\n\r\n"
                expected.append(want)
            with c.connect() as s, s.makefile("rb") as stream:
                def send():
                    at = 0
                    while at < len(data):
                        size = rng.choice([1, 2, 7, 100, 5000, 40000])
                        s.sendall(data[at : at + size])
                        at += size
                        if rng.random() < 0.3:
                            time.sleep(rng.random() * 0.003)
                    # The last replies still come after the client's side ends.
                    s.shutdown(socket.SHUT_WR)

                sender = threading.Thread(target=send)
                sender.start()
                for want in expected:
                    got = read_reply(stream).json()
                    assert all(got[key] == value for key, value in want.items()), (want, got)
                assert stream.read() == b""
                sender.join()
        except Exception as error:  # noqa: BLE001
            errors.append(repr(error)[:300])

    threads = [threading.Thread(target=client, args=(n,)) for n in range(24)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors, errors[:3]


@test
def large_uploads(c):
    body = b"x" * (1024 * 1024)
    assert c.request("POST", "/echo", body, {"Content-Type": "text/plain"}).json()["length"] == len(body)
    reply, closed = c.closed_after(b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1048577\r\n\r\n" + body)
    assert reply.status == 413 and closed


@test
def many_idle_connections(c):
    if "--workers" in sys.argv:
        return  # Each would hold a thread.
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    count = min(2000, soft - 100)
    idle = [c.connect() for _ in range(count)]
    started = time.monotonic()
    for _ in range(20):
        assert c.request("GET", "/health").status == 200
    assert time.monotonic() - started < 1
    for s in idle[:: count // 20]:
        s.sendall(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        with s.makefile("rb") as stream:
            assert read_reply(stream).status == 200
    for s in idle:
        s.close()


def main():
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (min(8192, hard), hard))
    if not SERVER.exists():
        sys.exit("build/server is missing; run scripts/build first")
    with tempfile.TemporaryDirectory() as scratch:
        scratch = Path(scratch)
        (scratch / "secret.txt").write_text("top secret")
        public = scratch / "public"
        (public / "css").mkdir(parents=True)
        (public / "index.html").write_text("<h1>home</h1>")
        (public / "css/site.css").write_text("body{}")
        (public / ".hidden").write_text("top secret")
        os.symlink(scratch, public / "escape")
        os.environ["STATIC_DIR"] = str(public)
        env = {**os.environ, "RATTLE_HTTP_TOKEN": TOKEN}
        command = [str(SERVER), "0", "--quiet", "--static", str(public), *sys.argv[1:]]
        with subprocess.Popen(command, stdout=subprocess.PIPE, env=env) as process:
            try:
                assert select([process.stdout], [], [], 10)[0], "startup timed out"
                line = process.stdout.readline().decode().strip()
                assert line.startswith("listening on http://127.0.0.1:"), line
                client = Client(int(line.rsplit(":", 1)[1]))
                failures = 0
                for function in TESTS:
                    started = time.monotonic()
                    try:
                        function(client)
                        outcome = "ok"
                    except Exception as error:  # noqa: BLE001
                        failures += 1
                        outcome = f"FAILED: {error!r}"
                    assert process.poll() is None, f"server exited during {function.__name__}"
                    print(f"{function.__name__:32} {time.monotonic() - started:6.2f}s {outcome}")
                print(f"{len(TESTS) - failures}/{len(TESTS)} socket tests passed")
                sys.exit(1 if failures else 0)
            finally:
                process.kill()


if __name__ == "__main__":
    main()
