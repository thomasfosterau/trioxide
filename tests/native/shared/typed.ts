import { createServer } from "node:http";

let requests = 0;
let greeting = "Hello";
greeting += "!";
let isReady = false;

function bump(): number {
  requests += 1;
  return requests;
}

const server = createServer((req, res) => {
  const count = bump();
  console.log(`request ${count}`);
  res.end(isReady ? greeting : "not yet");
});

server.listen(3000, () => {
  isReady = true;
  console.log("listening");
});
