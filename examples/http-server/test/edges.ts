// The corners of the supported subset, for native.test.js. Not a model of a good server.
import http from "node:http";
import { setTimeout as sleep } from "node:timers/promises";

let total = 0;
let last = "none";

function classify(n: number): string {
  if (n > 0) return "positive";
  else if (n < 0) {
    return "negative";
  }
  return Number.isNaN(n) ? "nan" : "zero";
}

async function countdown(from: number): Promise<number> {
  if (from <= 0) return total;
  total += 1;
  await sleep(1);
  return await countdown(from - 1);
}

http
  .createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://localhost");
    const path = url.pathname;
    const q = url.searchParams.get("q");
    if (path === "/head-only") {
      res.writeHead(200, { "X-Number": 1.5 });
      res.end();
    } else if (path === "/chunked") {
      res.writeHead(201, { "x-literal": "a b" });
      res.end("body");
    } else if (path === "/writes") {
      res.statusCode = 202;
      res.write("");
      res.write("one,");
      await sleep(5);
      res.write("two");
      res.end();
      res.end();
    } else if (path === "/empty") {
      res.end();
    } else if (path === "/no-content") {
      res.statusCode = 204;
      res.end("dropped");
    } else if (path === "/not-modified") {
      res.writeHead(304);
      return res.end();
    } else if (path === "/number") {
      const n = Number(q);
      res.end(`${n} ${-n} ${n + 1} ${n % 3} ${n / 7} ${classify(n)} ${JSON.stringify([n, -n])}`);
    } else if (path === "/string") {
      last = "q" + q + 1;
      const text = q ?? "";
      const found = q !== null && (text.includes("é") || text.startsWith("{") || !text.endsWith("}"));
      res.end(JSON.stringify({ q, last, found, search: url.search, "k\"é": [true, null, `\u0001\u2028${path}`] }));
    } else if (path === "/shadow") {
      const total = q ? "outer" : "none";
      {
        const total = 5;
        last = `${total * 2 - (3 - 1)}`;
      }
      res.end(total + last);
    } else if (path === "/countdown") {
      const n = await countdown(3);
      res.end(String(n));
    } else if (path === "/body") {
      let size = 0;
      let text = "";
      for await (const chunk of req) {
        text += chunk;
        size += Buffer.byteLength(chunk.toString());
      }
      res.end(`${req.method} ${size > 0} ${text}`);
    } else if (path === "/crash") {
      res.end("sent");
      res.write("too late");
    } else {
      res.end(last);
    }
  })
  .listen(Number(process.env.PORT), "127.0.0.1", () => {
    console.log("up", -0, 1e21, true);
  });
