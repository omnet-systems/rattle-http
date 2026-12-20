"""Exercise one local server on an OS-assigned port."""

import json
import socket
import subprocess
from pathlib import Path
from select import select

server = Path(__file__).resolve().parents[1] / "build/server"
with subprocess.Popen([server, "0"], stdout=subprocess.PIPE) as process:
    try:
        assert select([process.stdout], [], [], 10)[0], "startup timed out"
        line = process.stdout.readline().decode().strip()
        assert line.startswith("listening on http://127.0.0.1:"), line
        port = int(line.split(":")[-1])

        def request(data, status, head=False, after_continue=None):
            with socket.create_connection(("127.0.0.1", port), timeout=5) as s:
                s.sendall(data)
                with s.makefile("rb") as stream:
                    if after_continue is not None:
                        assert stream.readline() == b"HTTP/1.1 100 Continue\r\n"
                        assert stream.readline() == b"\r\n"
                        s.sendall(after_continue)
                    wire = stream.read()
            headers, body = wire.split(b"\r\n\r\n", 1)
            assert int(headers.split()[1]) == status, wire
            length = int(headers.split(b"Content-Length: ")[1].splitlines()[0])
            assert len(body) == (0 if head else length)
            return None if head else json.loads(body)

        for method in [b"GET", b"HEAD"]:
            result = request(
                method + b" /health HTTP/1.1\r\nHost: local\r\n\r\n",
                200,
                method == b"HEAD",
            )
            if method == b"GET":
                assert result == {"status": "ok"}
        post = b"POST /echo HTTP/1.1\r\nHost: local\r\n"
        data = ('a"\n☀' * 500).encode()
        result = request(
            post + f"Content-Length: {len(data)}\r\n\r\n".encode() + data, 200
        )
        assert result == {
            "body": data.decode(),
            "length": len(data),
            "content_type": None,
        }
        request(b"GET /missing HTTP/1.0\r\n\r\n", 404)
        request(b"GET / HTTP/1.1\r\n\r\n", 400)
        request(post + b"Content-Length: 0\r\nContent-Length: 1\r\n\r\n", 400)
        request(post + b"Content-Length: 65537\r\n\r\n", 413)
        request(post + b"Content-Length: 1\r\n\r\n\xff", 415)
        request(post + b"Transfer-Encoding: chunked\r\n\r\n", 501)
        request(post + b"\r\n", 411)
        result = request(
            post + b"Content-Length: 4\r\nExpect: 100-continue\r\n\r\n",
            200,
            after_continue=b"test",
        )
        assert result["body"] == "test"
        request(post + b"Host: duplicate\r\n\r\n", 400)
        request(post + b"X: a\r\n" * 64 + b"\r\n", 431)
        request(b"DELETE /health HTTP/1.0\r\n\r\n", 405)
        request(b"GET / HTTP/2.0\r\n\r\n", 505)
        # Split the delimiter across the server's 1024-byte read limit.
        prefix = b"GET /echo?one=two HTTP/1.1\r\nHost: local\r\nX: "
        result = request(prefix + b"x" * (1022 - len(prefix)) + b"\r\n\r\n", 200)
        assert result == {"query": "one=two"}
        print("16 loopback cases passed")
    finally:
        process.kill()
