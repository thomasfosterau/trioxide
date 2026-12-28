// Keeps to the subset that is compiled with its types.
import { createServer } from 'node:http';
import { setTimeout as sleep } from 'node:timers/promises';

const port = Number(process.env.PORT ?? '0');
let requests = 0;
let waiting = 0;

function busy(turns: number): number {
  let sum = 0;
  for (let i = 0; i < turns; i++) sum = (sum * 31 + i) % 1000003;
  return sum;
}

const server = createServer(async (req, res) => {
  requests++;
  if (req.url === '/busy') {
    res.end(`${busy(400000000) >= 0}`);
    return;
  }
  // Those that wait together are on one thread.
  waiting++;
  await sleep(300);
  res.end(`${waiting} ${requests}`);
  waiting--;
});

server.listen(port, '127.0.0.1', () => {
  console.log('listening');
});
