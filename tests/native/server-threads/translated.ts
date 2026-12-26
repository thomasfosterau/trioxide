// Uses what the typed subset doesn't have, so it is translated whole.
import { randomUUID } from 'node:crypto';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

const copy = randomUUID();
let requests = 0;

function answer(req: IncomingMessage, res: ServerResponse): void {
  requests++;
  if (req.url === '/busy') {
    const end = Date.now() + 1000;
    while (Date.now() < end);
  }
  if (req.url === '/throw') throw new Error('not caught');
  if (req.url === '/log') console.log('logged');
  if (req.url === '/exit') process.exit(3);
  const slow = req.url === '/slow' ? 700 : 100;
  setTimeout(() => res.end(JSON.stringify({ copy, requests, port: req.socket.localPort })), slow);
}

const server = createServer(answer);
// Another port than the first one's, though both ask for any.
const other = createServer(answer);
server.listen(0, '127.0.0.1', () => {
  other.listen(0, '127.0.0.1', () => {
    const ports = [server, other].map((it) => (it.address() as AddressInfo).port);
    console.log(`listening ${ports.join(' ')}`);
  });
});

process.on('SIGTERM', () => {
  other.close();
  server.close(() => process.exit(0));
});
