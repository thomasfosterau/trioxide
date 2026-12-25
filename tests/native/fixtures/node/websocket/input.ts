// WebSocket and its events, with servers of the program's own that send every kind of frame, right
// and wrong.

import { createHash } from 'node:crypto';
import { createServer, type Server, type Socket } from 'node:net';

type Frame = [first: number, data?: string | Buffer];
type Answer = (key: string, head: string) => string;

const ACCEPTS = (key: string): string =>
  createHash('sha1').update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
const HEAD = 'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n';
const answers = (more = ''): Answer => (key) => `${HEAD}Sec-WebSocket-Accept: ${ACCEPTS(key)}\r\n${more}\r\n`;
const DEFLATE = 'Sec-WebSocket-Extensions: permessage-deflate\r\n';

const pause = (time = 20): Promise<void> => new Promise((resolve) => setTimeout(resolve, time));
const show = (...values: unknown[]): void => console.log(...values);

/** A frame of a server, whose first byte says what it is. */
function framed([first, data = '']: Frame): Buffer {
  const bytes = Buffer.from(data as string);
  const length = bytes.length < 126 ? [bytes.length] : bytes.length < 65536
    ? [126, bytes.length >> 8, bytes.length & 255]
    : [127, 0, 0, 0, 0, ...[24, 16, 8, 0].map((shift) => (bytes.length >> shift) & 255)];
  return Buffer.concat([Buffer.from([first, ...length]), bytes]);
}

/** Reads the frames of a client, which are masked. */
function reader(onFrame: (first: number, data: Buffer) => void): (data: Buffer) => void {
  let rest = Buffer.alloc(0);
  return (data) => {
    rest = Buffer.concat([rest, data]);
    while (rest.length >= 2) {
      const short = rest[1]! & 127;
      const start = short === 126 ? 4 : short === 127 ? 10 : 2;
      if (rest.length < start + 4) return;
      const length = short === 126 ? rest.readUInt16BE(2) : short === 127 ? Number(rest.readBigUInt64BE(2)) : short;
      if (rest.length < start + 4 + length) return;
      if (rest[1]! < 128) show('not masked');
      const mask = rest.subarray(start, start + 4);
      const body = Buffer.from(rest.subarray(start + 4, start + 4 + length)).map((byte, index) => byte ^ mask[index & 3]!);
      const first = rest[0]!;
      rest = rest.subarray(start + 4 + length);
      onFrame(first, Buffer.from(body));
    }
  };
}

/** Listens for clients, shows what they send, and sends frames. */
async function serve(
  answer: Answer, onOpen: (socket: Socket, head: string) => void, onFrame?: (socket: Socket, first: number, data: Buffer) => void,
): Promise<[Server, string]> {
  const server = createServer((socket) => {
    let head = '';
    let read: ((data: Buffer) => void) | undefined;
    socket.on('error', () => {});
    socket.on('data', (data) => {
      if (read !== undefined) {
        read(data);
        return;
      }
      head += data.toString('latin1');
      if (!head.endsWith('\r\n\r\n')) return;
      read = reader((first, body) => {
        show('server got', first, body.length < 100 ? body.toString() : body.length);
        onFrame?.(socket, first, body);
      });
      socket.write(answer(/sec-websocket-key: (.*)\r\n/i.exec(head)![1]!, head), 'latin1');
      onOpen(socket, head);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return [server, `ws://127.0.0.1:${(server.address() as { port: number }).port}`];
}

/** Shows all events of a socket until it's closed. */
async function watch(socket: WebSocket): Promise<void> {
  await new Promise<void>((resolve) => {
    socket.onopen = (event) => show(event.type, socket.readyState, socket.protocol, socket.extensions, event.target === socket);
    socket.onerror = (event) => {
      const { message, error } = event as ErrorEvent;
      show(event.constructor.name, message, error?.message === message, socket.readyState);
    };
    socket.onmessage = ({ data, origin }) => show('message', data, origin === new URL(socket.url).origin);
    socket.onclose = (event) => {
      show(event.constructor.name, event.code, event.reason, event.wasClean, socket.readyState);
      resolve();
    };
  });
  await pause();
}

const TEXT = 0x81;
const BINARY = 0x82;
const CLOSE = 0x88;
const PING = 0x89;
const PONG = 0x8a;
const code = (number: number, reason: string | Buffer = ''): Buffer =>
  Buffer.concat([Buffer.from([number >> 8, number & 255]), Buffer.from(reason as string)]);

async function handshakes(): Promise<void> {
  const accept = (key: string) => `Sec-WebSocket-Accept: ${ACCEPTS(key)}\r\n`;
  const cases: [Answer, string[]?][] = [
    [() => 'HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n'],
    [() => 'HTTP/1.1 400 Bad\r\n\r\n'],
    [() => 'nonsense\r\n\r\n'],
    [(key) => `HTTP/1.1 101 X\r\nUpgrade: other\r\nConnection: upgrade\r\n${accept(key)}\r\n`],
    [(key) => `HTTP/1.1 101 X\r\nUpgrade: WebSocket\r\nConnection: upgrade, x\r\n${accept(key)}\r\n`],
    [() => `${HEAD}\r\n`],
    [() => `${HEAD}Sec-WebSocket-Accept: x\r\n\r\n`],
    [answers(), ['a']],
    [answers('Sec-WebSocket-Protocol: b\r\n'), ['a']],
    [answers('Sec-WebSocket-Protocol: b\r\n')],
    [answers('Sec-WebSocket-Extensions: other\r\n')],
    [answers('Sec-WebSocket-Protocol: b\r\n'), ['a', 'b']],
    [answers('Sec-WebSocket-Extensions: permessage-deflate; server_max_window_bits=12; server_no_context_takeover\r\n')],
  ];
  for (const [answer, protocols] of cases) {
    const [server, url] = await serve(answer, (socket) => void setTimeout(() => socket.end(), 10));
    await watch(new WebSocket(url, protocols));
    server.close();
  }
  const [server, url] = await serve(answers('Sec-WebSocket-Protocol: x\r\n'), (socket, head) => {
    show(head.replace(/(host|key): .*\r/gi, '$1\r'));
    socket.write(framed([CLOSE, code(1000)]));
    socket.end();
  });
  const options = { protocols: ['x', 'y'], headers: { 'X-Own': 'yes', cookie: 'a=b', 'User-Agent': 'me' } };
  await watch(new WebSocket(`${url.replace('ws:', 'http:')}/path?query=1`, options as never));
  server.close();
  await watch(new WebSocket(url));
}

/** What a client does with frames that aren't its own. */
async function frames(): Promise<void> {
  const cases: [string, Frame[], string?][] = [
    ['texts', [[TEXT, 'héllo'], [TEXT], [TEXT, 'x'.repeat(200)], [CLOSE, code(1000, 'bye')]]],
    ['bytes', [[BINARY, Buffer.from([1, 2, 3])], [CLOSE]]],
    ['parts', [[1, 'one '], [PING, 'ping'], [0, 'two '], [PONG, 'pong'], [0x80, 'three'], [CLOSE, code(3000)]]],
    ['compressed', [
      [0xc1, Buffer.from('f248cdc9c90700', 'hex')], [0xc1, Buffer.from('f200110000', 'hex')], [TEXT, 'plain'],
      [0x41, Buffer.from('f248cd', 'hex')], [0x80, Buffer.from('c9c90700', 'hex')], [CLOSE, code(1001)],
    ], DEFLATE],
    ['no code', [[CLOSE]]],
    ['no more after close', [[CLOSE, code(4999)], [TEXT, 'late']]],
    ['invalid opcode', [[0x83]]],
    ['reserved bit', [[0xc1, 'x']]],
    ['other bits', [[0xa1, 'x']]],
    ['long ping', [[PING, 'x'.repeat(126)]]],
    ['ping in parts', [[9, 'x']]],
    ['no start', [[0x80, 'x']]],
    ['two starts', [[1, 'x'], [1, 'y']]],
    ['not UTF-8', [[TEXT, Buffer.from([0xff])]]],
    ['invalid code', [[CLOSE, code(1005)]]],
    ['half a code', [[CLOSE, 'x']]],
    ['invalid reason', [[CLOSE, code(1000, Buffer.from([0xff]))]]],
  ];
  for (const [name, list, extension] of cases) {
    show('---', name);
    // Node decompresses on another thread, so the client may take a while to answer.
    const [server, url] = await serve(answers(extension), (socket) => {
      for (const frame of list) socket.write(framed(frame));
      const timer = setTimeout(() => socket.end(), 2000);
      socket.on('close', () => clearTimeout(timer));
    }, (socket, first) => {
      if (first === CLOSE) socket.end();
    });
    const socket = new WebSocket(url);
    socket.binaryType = 'arraybuffer';
    await watch(socket);
    server.close();
  }
  for (const bytes of [[0x81, 0x81, 0, 0, 0, 0, 0], [0x82, 127, 0, 0, 0, 1, 0, 0, 0, 0], [0x82, 127, 0, 0, 0, 0, 0x7f, 0, 0, 0]]) {
    show('--- bytes', bytes.length);
    const [server, url] = await serve(answers(), (socket) => {
      // One at a time
      bytes.forEach((byte, index) => setTimeout(() => socket.write(Buffer.from([byte])), index * 2));
      setTimeout(() => socket.end(), 60);
    });
    await watch(new WebSocket(url));
    server.close();
  }
}

/** A conversation, and closing from this side. */
async function conversation(): Promise<void> {
  const [server, url] = await serve(answers(), () => {}, (socket, first, data) => {
    socket.write(framed([first, data]));
    if (first === CLOSE) socket.end();
  });
  const socket = new WebSocket(url);
  try {
    socket.send('early');
  } catch (error) {
    show(String(error));
  }
  await new Promise((resolve) => socket.addEventListener('open', resolve, { once: true }));
  const received: unknown[] = [];
  socket.addEventListener('message', ({ data }) => received.push(data));
  socket.send('text \ud800');
  socket.send(12 as never);
  socket.send(new Uint8Array([1, 2, 3]).subarray(1));
  socket.send(new Blob(['a ', 'blob']));
  socket.send(new Uint8Array([4]).buffer);
  socket.send('x'.repeat(70_000));
  socket.send('last');
  show(socket.bufferedAmount);
  while (received.length < 7) await pause(5);
  await pause();
  for (const data of received) {
    if (data instanceof Blob) show('blob', data.size, data.type, new Uint8Array(await data.arrayBuffer()));
    else show(typeof data, String(data).length, String(data).slice(0, 20));
  }
  show(socket.bufferedAmount, socket.readyState);
  const closed = new Promise<CloseEvent>((resolve) => socket.addEventListener('close', resolve));
  socket.close(3001, 'dône');
  show(socket.readyState);
  socket.send('ignored');
  socket.close();
  const event = await closed;
  show(event.code, event.reason, event.wasClean, socket.readyState);
  for (const args of [[], [1000], [4000, '']] as [number?, string?][]) {
    const other = new WebSocket(url);
    other.onopen = () => other.close(...args);
    const ended = new Promise<CloseEvent>((resolve) => (other.onclose = resolve));
    show((await ended).code, (await ended).wasClean);
  }
  const early = new WebSocket(url);
  early.onerror = (event) => show((event as ErrorEvent).message, early.readyState);
  early.onclose = (event) => show(event.code, early.readyState);
  early.close();
  show(early.readyState);
  // A server that goes away
  await pause();
  server.close();
  const [other, address] = await serve(answers(), (socket) => void setTimeout(() => socket.destroy(), 10));
  await watch(new WebSocket(address));
  other.close();
}

function attempt(action: () => unknown): void {
  try {
    show(action());
  } catch (error) {
    const { name, message, code } = error as Error & { code: unknown };
    show(name, message, code);
  }
}

function classes(): void {
  const event = new MessageEvent('x', { data: 1, origin: 2, lastEventId: 3, bubbles: true } as never);
  show(event.data, event.origin, event.lastEventId, event.source, event.ports, event.bubbles, Object.isFrozen(event.ports));
  show(event.initMessageEvent.length, String(event), Object.keys(MessageEvent.prototype), event instanceof Event);
  const Socket = WebSocket as unknown as new (...args: unknown[]) => WebSocket;
  const Message = MessageEvent as unknown as new (...args: unknown[]) => MessageEvent;
  const url = 'ws://127.0.0.1:1/';
  for (const action of [
    () => new Message(), () => new Message('x', { ports: [1] }), () => new Message('x', { source: 1 }),
    () => new Message('x', { ports: 1 }), () => new Message('x', 1), () => new Message('x', null).type,
    () => new Message(Symbol()), () => MessageEvent.prototype.data,
    () => new Socket(), () => new Socket('x'), () => new Socket('ftp://x'), () => new Socket('ws://x#'), () => new Socket('ws://x:99999'),
    () => new Socket(url, ['a', 'A']), () => new Socket(url, 'a b'), () => new Socket(url, ''), () => new Socket(url, Symbol()),
    () => new Socket(url, [Symbol()]), () => new Socket(url, { protocols: Symbol() }), () => new Socket(url, { headers: 1 }),
    () => new Socket(Symbol()), () => WebSocket.prototype.url, () => WebSocket.prototype.send('x'),
    () => [WebSocket.length, WebSocket.OPEN, WebSocket.prototype.CLOSED, Object.keys(WebSocket), Object.keys(WebSocket.prototype)],
  ]) attempt(action);
  const socket = new Socket('https://127.0.0.1:1/a b?c') as WebSocket & { onopen: unknown };
  socket.onerror = () => {};
  for (const action of [
    () => socket.url, () => String(socket), () => (socket.send as () => void)(), () => socket.close(1), () => socket.close(1001),
    () => socket.close(1000, 'é'.repeat(62)), () => socket.close(Symbol() as never), () => socket.close(undefined, Symbol() as never),
    () => socket.binaryType, () => ((socket as { binaryType: string }).binaryType = 'x', socket.binaryType),
    () => (socket.onopen = 1, socket.onopen), () => socket.bufferedAmount, () => socket.close(NaN),
  ]) attempt(action);
}

export async function main(): Promise<void> {
  classes();
  await handshakes();
  await frames();
  await conversation();
}
