// Everything here is an error: the binary has no JS engine to fall back to.
import { readFile } from "node:fs/promises";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";
import { double, shout, sum } from "./numbers.js";

var old = 1;
const names = ["a", "b"];
const limit = 10;

async function later(): Promise<number> {
  await sleep(1);
  return 1;
}

function maybe(n: number): string {
  if (n > 1) return "many";
}

async function firstChunk(req: IncomingMessage): Promise<string> {
  for await (const chunk of req) return String(chunk);
  return "";
}

const server = createServer(async (req, res) => {
  const agent = req.headers["user-agent"];
  const url = new URL("http://localhost" + req.url);
  const q = url.searchParams.get("q");
  double(q);
  double("2" as unknown as number);
  sum([1, 2]);
  shout("a");
  const n = later();
  limit += 1;
  let count = 1;
  count = "two";
  const early = count2;
  const count2 = 2;
  try {
    res.end(q);
  } catch {}
  for (let i = 0; i < 3; i++) res.write("x");
  if (q === undefined) res.end();
  if (req) res.end();
  const name = q || "nobody";
  res.setHeader("x-name", `hi ${name}`);
  res.setHeader("Transfer-Encoding", "chunked");
  res.end(JSON.stringify({ 1: "a", b: agent, b: url }));
  res.end(req.url?.trim());
  console.log(q, 1);
  createServer(() => {}).listen(1);
});

server.listen(8080, async () => {});
