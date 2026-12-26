import { createServer, type IncomingMessage } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";

let greeting = "Hello";
greeting += "!";

async function read(req: IncomingMessage): Promise<string> {
  let body = "";
  for await (const chunk of req) {
    body += chunk;
  }
  return body;
}

const server = createServer(async (req, res) => {
  const body = await read(req);
  await sleep(1);
  res.end(`${greeting} ${body}`);
});

server.listen(3000, () => {
  console.log(`listening: ${greeting}`);
});
