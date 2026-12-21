"""Python's http.server with a thread per connection: /plaintext and /json."""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    # Headers and body go out in two writes; without this, Nagle's algorithm
    # holds the second for a delayed ACK, about 40 ms.
    disable_nagle_algorithm = True

    def do_GET(self):
        if self.path == "/plaintext":
            body, kind = b"Hello, World!", "text/plain; charset=utf-8"
        elif self.path == "/json":
            body, kind = json.dumps({"message": "Hello, World!"}).encode(), "application/json"
        else:
            body, kind = b"", "text/plain"
        self.send_response(200 if body else 404)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


port = int(sys.argv[1]) if len(sys.argv) > 1 else 8086
server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
print(f"listening on http://127.0.0.1:{server.server_address[1]}", flush=True)
server.serve_forever()
