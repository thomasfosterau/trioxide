import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";
import { countPrimes, fib } from "./math.js";

const port = Number(process.env.PORT ?? "3000");
let requests = 0;

function sendJson(res: ServerResponse, status: number, body: string): void {
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Content-Length": Buffer.byteLength(body),
  });
  res.end(body);
}

async function readBody(req: IncomingMessage): Promise<string> {
  let body = "";
  for await (const chunk of req) {
    body += chunk;
  }
  return body;
}

const server = createServer(async (req, res) => {
  requests++;
  const url = new URL(`http://localhost${req.url}`);
  const path = url.pathname;

  if (path === "/") {
    res.setHeader("Content-Type", "text/plain; charset=utf-8");
    res.end(`Hello from request #${requests}!\n`);
  } else if (path === "/greet") {
    const name = url.searchParams.get("name") ?? "world";
    sendJson(res, 200, JSON.stringify({ greeting: `Hello, ${name}!`, length: name.length }));
  } else if (path === "/fib" || path === "/primes") {
    const n = Number(url.searchParams.get("n") ?? "30");
    const max = path === "/fib" ? 40 : 1_000_000;
    if (!Number.isInteger(n) || n < 0 || n > max) {
      sendJson(res, 400, JSON.stringify({ error: `n must be an integer from 0 to ${max}` }));
      return;
    }
    const result = path === "/fib" ? fib(n) : countPrimes(n);
    sendJson(res, 200, JSON.stringify({ n, result }));
  } else if (path === "/echo" && req.method === "POST") {
    const body = await readBody(req);
    sendJson(res, 200, JSON.stringify({ body, length: body.length }));
  } else if (path === "/slow") {
    res.write("waiting");
    await sleep(250);
    res.end("... done\n");
  } else {
    sendJson(res, 404, JSON.stringify({ error: "not found", method: req.method, path }));
  }
});

server.listen(port, () => {
  console.log(`Listening on http://localhost:${port}`);
});
