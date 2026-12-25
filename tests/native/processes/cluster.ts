// A cluster: workers that share the servers of the program.

import cluster, { type Worker } from 'node:cluster';
import dgram from 'node:dgram';
import { once } from 'node:events';
import http from 'node:http';
import net from 'node:net';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const mode = process.env.MODE;

async function get(port: number, path = '/') {
  const response = await fetch(`http://127.0.0.1:${port}${path}`, { headers: { connection: 'close' } });
  return response.text();
}

async function text(stream: AsyncIterable<Buffer>) {
  let all = '';
  for await (const chunk of stream) all += chunk;
  return all;
}

/** What the workers do. */
function work() {
  const id = cluster.worker!.id;
  const env = 'NODE_UNIQUE_ID' in process.env;
  switch (mode) {
    case 'http':
      http
        .createServer((request, response) => {
          if (request.url === '/exit') response.end('leaving', () => cluster.worker!.disconnect());
          else response.end(`worker ${id}`);
        })
        .listen(0, '127.0.0.1', function (this: http.Server) {
          const { family } = this.address() as AddressInfo;
          process.send!({ id, env, family, isWorker: cluster.isWorker, primary: cluster.isPrimary });
        });
      break;
    case 'taken':
      net
        .createServer()
        .on('error', (error: NodeJS.ErrnoException) => {
          console.log(error.message.replace(/\d+$/, 'port'), error.code, error.syscall);
          process.exit(3);
        })
        .listen(Number(process.env.PORT), '127.0.0.1');
      break;
    case 'path':
      net.createServer((socket) => socket.end(`path ${id}`)).listen(process.env.SOCKET);
      break;
    case 'own': {
      const server = net.createServer((socket) => socket.end(`own ${id}`));
      server.listen({ port: 0, host: '127.0.0.1', exclusive: true }, () => {
        process.send!((server.address() as AddressInfo).port);
      });
      break;
    }
    case 'packets': {
      const socket = dgram.createSocket('udp4');
      socket.on('message', (data, from) => socket.send(`${data} back`, from.port, from.address));
      socket.bind(0, '127.0.0.1', () => process.send!(socket.address().port));
      break;
    }
    case 'messages':
      process.on('message', (message) => {
        if (message === 'crash') process.exit(7);
        cluster.worker!.send(`${message} heard by ${id}`);
      });
  }
}

function start(settings: Record<string, string>) {
  return cluster.fork({ MODE: '', ...settings });
}

async function stop(workers: Worker[]) {
  const exits = workers.map((worker) => once(worker, 'exit'));
  for (const worker of workers) worker.disconnect();
  console.log('exits', await Promise.all(exits));
}

async function lead() {
  console.log(cluster.isPrimary, cluster.isMaster, cluster.isWorker, cluster.schedulingPolicy === cluster.SCHED_RR);
  {
    const events: string[] = [];
    for (const name of ['fork', 'online', 'disconnect', 'exit']) {
      cluster.on(name, (worker: Worker) => events.push(`${name} ${worker.id}`));
    }
    const workers = [start({ MODE: 'http' }), start({ MODE: 'http' })];
    const ports = workers.map(async (worker) => {
      const [address] = await once(worker, 'listening');
      const { port, ...rest } = address as AddressInfo;
      return { port, rest };
    });
    const messages = await Promise.all(workers.map((worker) => once(worker, 'message')));
    console.log(messages.map(([message]) => message));
    const [first, second] = await Promise.all(ports);
    const { port, rest } = first!;
    console.log(rest, second!.rest, port === second!.port, Object.keys(cluster.workers!), workers.map((it) => [it.isConnected(), it.isDead()]));

    const seen = new Map<string, number>();
    for (let i = 0; i < 20; i++) {
      const answer = await get(port);
      seen.set(answer, (seen.get(answer) ?? 0) + 1);
    }
    console.log([...seen].sort());

    // One leaves on its own, and the other gets all that comes.
    const [left] = await Promise.all([once(cluster, 'exit'), get(port, '/exit')]);
    const gone = left[0] as Worker;
    console.log(gone.exitedAfterDisconnect, gone.isDead(), left.slice(1), Object.keys(cluster.workers!).length);
    const answers = new Set(await Promise.all(Array.from({ length: 5 }, () => get(port))));
    console.log(answers.size, answers.has(`worker ${gone.id}`));
    const last = once(cluster, 'exit');
    await new Promise<void>((resolve) => cluster.disconnect(resolve));
    await last;
    console.log(Object.keys(cluster.workers!), events.sort());
    console.log(await get(port).catch((error) => error.cause.code));
  }
  {
    const server = net.createServer().listen(0, '127.0.0.1');
    await once(server, 'listening');
    const worker = start({ MODE: 'taken', PORT: `${(server.address() as AddressInfo).port}` });
    console.log(await once(worker, 'exit'), worker.exitedAfterDisconnect);
    server.close();
  }
  {
    const path = join(tmpdir(), `trioxide-cluster-${process.pid}`);
    const worker = start({ MODE: 'path', SOCKET: path });
    const [address] = await once(worker, 'listening');
    console.log(address.address === path, address.port, address.addressType);
    console.log(await text(net.connect(path)));
    await stop([worker]);
  }
  {
    const workers = [start({ MODE: 'own' }), start({ MODE: 'own' })];
    const ports = await Promise.all(workers.map(async (worker) => (await once(worker, 'message'))[0] as number));
    console.log(ports[0] !== ports[1]);
    for (const port of ports) console.log(await text(net.connect(port, '127.0.0.1')));
    // Their servers aren't the cluster's, so they would stay open.
    for (const worker of workers) worker.kill();
    await Promise.all(workers.map((worker) => once(worker, 'exit')));
  }
  {
    const worker = start({ MODE: 'packets' });
    const [[address], [port]] = await Promise.all([once(worker, 'listening'), once(worker, 'message')]);
    console.log(address.addressType, address.address, address.port === port);
    const client = dgram.createSocket('udp4');
    client.send('there and', port as number, '127.0.0.1');
    console.log(`${(await once(client, 'message'))[0]}`);
    client.close();
    await stop([worker]);
  }
  {
    const worker = start({ MODE: 'messages' });
    cluster.once('message', (from: Worker, message) => console.log('cluster', from === worker, message));
    worker.send('hello');
    console.log(await once(worker, 'message'));
    worker.send('crash');
    console.log(await once(worker, 'exit'), worker.exitedAfterDisconnect, worker.process.exitCode);
    const killed = start({ MODE: 'messages' });
    await once(killed, 'online');
    killed.kill();
    console.log(await once(killed, 'exit'), killed.isDead());
  }
  cluster.setupPrimary({ exec: join(import.meta.dirname, 'child.js'), args: ['echo'], silent: true });
  const worker = cluster.fork();
  console.log(cluster.settings.args, cluster.settings.silent, worker.process.stdout !== null);
  worker.kill('SIGKILL');
  console.log(await once(worker, 'exit'));
}

if (cluster.isPrimary) await lead();
else work();
