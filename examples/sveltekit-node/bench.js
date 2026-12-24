// Requests per second of the app in Node and as a native binary, over keep-alive connections.
//
//   node bench.js [seconds per measurement] [connections]
//
// Set TRIOXIDE_BIN and SERVER_BIN as for the tests. The servers are measured in turn, so what else
// the machine does affects both, and each number is the median of three.

import { once } from "node:events";
import { connect } from "node:net";
import { startBoth } from "./servers.js";

const seconds = Number(process.argv[2] ?? 2);
const connections = Number(process.argv[3] ?? 8);
const ROUNDS = 3;
const PATHS = ["/", "/about", "/products", "/products/small-lamp", "/api/products"];

/** Sends requests over one connection, one after another, and returns how many were answered. */
async function client(port, path, end) {
  const socket = connect(port, "127.0.0.1").setNoDelay();
  await once(socket, "connect");
  const message = `GET ${path} HTTP/1.1\r\nHost: shop.test\r\n\r\n`;
  let count = 0;
  let left = -1;
  let head = "";
  return new Promise((resolve, reject) => {
    socket.on("error", reject);
    socket.on("data", (chunk) => {
      if (left < 0) {
        head += chunk.toString("latin1");
        const bodyAt = head.indexOf("\r\n\r\n") + 4;
        if (bodyAt < 4) return;
        const length = /^HTTP\/1.1 200 [^]*\r\ncontent-length: (\d+)/i.exec(head);
        if (!length) return reject(new Error(`unexpected answer: ${head.slice(0, 500)}`));
        left = bodyAt + Number(length[1]) - head.length;
        head = "";
      } else {
        left -= chunk.length;
      }
      if (left > 0) return;
      left = -1;
      count++;
      if (performance.now() < end) return void socket.write(message);
      socket.destroy();
      resolve(count);
    });
    socket.write(message);
  });
}

async function measure({ port }, path) {
  const start = performance.now();
  const counts = Array.from({ length: connections }, () => client(port, path, start + seconds * 1000));
  const total = (await Promise.all(counts)).reduce((a, b) => a + b);
  return (total * 1000) / (performance.now() - start);
}

const servers = await startBoth();
console.log("path".padEnd(24), "Node".padStart(8), "native".padStart(8), "native/Node");
for (const path of PATHS) {
  for (const server of servers) await measure(server, path);
  const rates = [[], []];
  for (let i = 0; i < ROUNDS; i++) {
    for (const [own, server] of servers.entries()) rates[own].push(await measure(server, path));
  }
  const [node, native] = rates.map((own) => own.sort((a, b) => a - b)[Math.floor(ROUNDS / 2)]);
  const shown = [node, native].map((rate) => rate.toFixed(0).padStart(8));
  console.log(path.padEnd(24), ...shown, (native / node).toFixed(2).padStart(11));
}
for (const { child } of servers) child.kill();
