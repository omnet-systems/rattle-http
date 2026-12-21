// Node.js http, one process: /plaintext and /json.
const http = require("http");
const port = Number(process.argv[2] || 8084);
const server = http.createServer((request, response) => {
  if (request.url === "/plaintext") {
    response.writeHead(200, { "Content-Type": "text/plain; charset=utf-8", "Content-Length": 13 });
    response.end("Hello, World!");
  } else if (request.url === "/json") {
    const body = JSON.stringify({ message: "Hello, World!" });
    response.writeHead(200, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) });
    response.end(body);
  } else {
    response.writeHead(404, { "Content-Length": 0 });
    response.end();
  }
});
server.keepAliveTimeout = 5000;
server.listen(port, "127.0.0.1", () => {
  console.log(`listening on http://127.0.0.1:${server.address().port}`);
});
