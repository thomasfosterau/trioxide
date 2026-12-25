// The frames that a server of `node:http2` sends, also to clients that break the rules.

import { once } from 'node:events';
import * as http2 from 'node:http2';
import type { Http2Server, ServerHttp2Stream } from 'node:http2';
import { connect, createServer, type AddressInfo } from 'node:net';

const TYPES = [
  'DATA', 'HEADERS', 'PRIORITY', 'RST_STREAM', 'SETTINGS', 'PUSH_PROMISE', 'PING', 'GOAWAY', 'WINDOW_UPDATE',
  'CONTINUATION', 'ALTSVC', '', 'ORIGIN',
];
const [DATA, HEADERS, PRIORITY, RESET, SETTINGS, PUSH, PING, GOAWAY, WINDOW, CONTINUATION] = TYPES.keys();
const END_STREAM = 1;
const ACK = 1;
const END_HEADERS = 4;

function frame(type: number, flags: number, id: number, payload: Uint8Array = Buffer.alloc(0)) {
  const head = Buffer.alloc(9);
  head.writeUIntBE(payload.length, 0, 3);
  head[3] = type;
  head[4] = flags;
  head.writeUInt32BE(id, 5);
  return Buffer.concat([head, payload]);
}

/** Prints whole frames, and returns the rest. */
function print(bytes: Buffer) {
  let start = 0;
  while (bytes.length - start >= 9) {
    const length = bytes.readUIntBE(start, 3);
    const end = start + 9 + length;
    if (bytes.length < end) break;
    const payload = length <= 60 ? bytes.toString('hex', start + 9, end) : length;
    console.log(TYPES[bytes[start + 3]], bytes[start + 4], bytes.readUInt32BE(start + 5), payload);
    start = end;
  }
  return bytes.subarray(start);
}

const PREFACE = Buffer.from('PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n');
const START = Buffer.concat([PREFACE, frame(SETTINGS, 0, 0)]);
const HOST = Buffer.concat([Buffer.from([0x41, 11]), Buffer.from('example.org')]);
const GET = Buffer.concat([Buffer.from([0x82, 0x86, 0x84]), HOST]);
const POST = Buffer.concat([Buffer.from([0x83, 0x86, 0x84]), HOST]);
const REQUEST = frame(HEADERS, END_STREAM | END_HEADERS, 1, GET);

async function serve(name: string, prepare: (server: Http2Server) => void, ...steps: Uint8Array[]) {
  console.log('==', name);
  const server = http2.createServer();
  prepare(server);
  // The client may know first, so this is told last.
  const errors: string[] = [];
  server.on('sessionError', (error: any) => errors.push(`${error.code} ${error.message}`));
  server.listen(0);
  await once(server, 'listening');
  const socket = connect((server.address() as AddressInfo).port);
  let rest: Buffer = Buffer.alloc(0);
  socket.on('data', (bytes) => (rest = print(Buffer.concat([rest, bytes]))));
  socket.on('error', () => {});
  const ended = once(socket, 'close').then(() => console.log('closed'));
  for (const step of steps) {
    socket.write(step);
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  socket.end();
  await ended;
  server.close();
  await once(server, 'close');
  if (errors.length > 0) console.log(errors);
}

const answering = (answer: (stream: ServerHttp2Stream) => void) => (server: Http2Server) => {
  server.on('stream', (stream) => {
    stream.on('error', () => {});
    answer(stream);
  });
};
const nothing = () => {};
const plain = { sendDate: false };

async function answers() {
  await serve('a body', answering((stream) => {
    stream.respond({ 'content-type': 'text/plain' }, plain);
    stream.end('hello');
  }), START, REQUEST, frame(SETTINGS, ACK, 0));
  await serve('no body', answering((stream) => {
    stream.respond({ ':status': 204 }, plain);
    stream.end();
  }), START, REQUEST);
  await serve('two bodies', answering((stream) => {
    stream.respond({}, plain);
    stream.end(Buffer.alloc(50_000));
  }), Buffer.concat([
    PREFACE, frame(SETTINGS, 0, 0, Buffer.from([0, 4, 0, 1, 0, 0])), frame(WINDOW, 0, 0, Buffer.from([0, 16, 0, 0])),
    REQUEST, frame(HEADERS, END_STREAM | END_HEADERS, 3, GET),
  ]));
  const upload = [
    Buffer.concat([START, frame(HEADERS, END_HEADERS, 1, POST)]),
    ...Array.from({ length: 4 }, () => frame(DATA, 0, 1, Buffer.alloc(16_000))), frame(DATA, END_STREAM, 1),
  ];
  await serve('an upload', answering((stream) => {
    stream.respond({}, plain);
    stream.resume();
    stream.on('end', () => stream.end('x'));
  }), ...upload);
  await serve('an upload that nobody reads', answering((stream) => stream.respond({}, plain)), ...upload);
  await serve('trailers', answering((stream) => {
    stream.respond({}, { ...plain, waitForTrailers: true });
    stream.on('wantTrailers', () => stream.sendTrailers({ a: 'b' }));
    stream.end('hi');
  }), START, REQUEST);
  await serve('no trailers', (server) => server.on('request', (_, response) => {
    response.sendDate = false;
    response.end('hi');
  }), START, REQUEST);
  await serve('a push', answering((stream) => {
    stream.session!.altsvc('h2=":8000"', stream.id!);
    stream.pushStream({ ':path': '/x' }, (_, pushed) => {
      pushed.respond({}, plain);
      pushed.end('pushed');
    });
    stream.respond({}, plain);
    stream.end('ok');
  }), START, REQUEST);
  await serve('long headers', answering((stream) => {
    stream.respond({ x: 'y'.repeat(20_000) }, plain);
    stream.end();
  }), START, Buffer.concat([
    frame(HEADERS, END_STREAM, 1, GET.subarray(0, 3)), frame(CONTINUATION, END_HEADERS, 1, GET.subarray(3)),
  ]));
}

async function mistakes() {
  const eight = Buffer.alloc(8);
  await serve('HTTP/1', nothing, Buffer.from('GET / HTTP/1.1\r\nhost: example.org\r\n\r\n'));
  await serve('no settings', nothing, PREFACE, frame(PING, 0, 0, eight));
  await serve('a ping', nothing, START, frame(PING, 0, 0, Buffer.from('12345678')));
  await serve('an answer to no ping', nothing, START, frame(PING, ACK, 0, eight));
  await serve('data without a stream', nothing, START, frame(DATA, 0, 1, eight));
  await serve('the end of no stream', nothing, START, frame(RESET, 0, 1, Buffer.alloc(4)));
  await serve('an even number', nothing, START, frame(HEADERS, END_STREAM | END_HEADERS, 2, GET));
  const upper = Buffer.concat([GET, Buffer.from([0, 1]), Buffer.from('A'), Buffer.from([1]), Buffer.from('b')]);
  await serve('an uppercase name', nothing, START, frame(HEADERS, END_STREAM | END_HEADERS, 1, upper));
  await serve('nonsense for headers', nothing, START, frame(HEADERS, END_STREAM | END_HEADERS, 1, Buffer.from([0xff, 0xff])));
  await serve('a window that is too large', nothing, START, frame(WINDOW, 0, 0, Buffer.from([0x7f, 0xff, 0xff, 0xff])));
  await serve('a window that stays', nothing, START, frame(WINDOW, 0, 0, Buffer.alloc(4)));
  await serve('a long ping', nothing, START, frame(PING, 0, 0, Buffer.alloc(9)));
  await serve('a long frame', nothing, START, frame(DATA, 0, 1, Buffer.alloc(16_385)));
}

/** What breaks the rules of a stream that is there. */
async function streams() {
  const respond = answering((stream) => stream.respond({}, plain));
  const eight = Buffer.alloc(8);
  const upload = frame(HEADERS, END_HEADERS, 1, POST);
  const blocks = Array.from({ length: 5 }, () => frame(DATA, 0, 1, Buffer.alloc(16_000)));
  const last = END_STREAM | END_HEADERS;
  const itself = Buffer.from([0, 0, 0, 1, 1]);
  const cases: [string, ...Uint8Array[]][] = [
    ['data after the end', REQUEST, frame(DATA, 0, 1, eight)],
    ['headers after the end', REQUEST, REQUEST],
    ['more than the window', upload, ...blocks],
    ['more padding than data', upload, frame(DATA, 8, 1, Buffer.from([9, 1, 1]))],
    ['padding of no length', upload, frame(DATA, 8, 1)],
    ['more padding than headers', frame(HEADERS, last | 8, 1, Buffer.concat([Buffer.from([99]), GET]))],
    ['a continuation of nothing', frame(CONTINUATION, END_HEADERS, 1, POST)],
    ['headers that stop', frame(HEADERS, 0, 1, POST), frame(PING, 0, 0, eight)],
    ['headers that depend on themselves', frame(HEADERS, last | 0x20, 1, Buffer.concat([itself, GET]))],
    ['a priority that depends on itself', frame(PRIORITY, 0, 1, itself)],
    ['a push by a client', frame(PUSH, END_HEADERS, 1, Buffer.concat([Buffer.from([0, 0, 0, 2]), GET]))],
    ['settings of a wrong length', frame(SETTINGS, 0, 0, Buffer.alloc(5))],
    ['settings that are not allowed', frame(SETTINGS, 0, 0, Buffer.from([0, 2, 0, 0, 0, 9]))],
    ['more answers to settings than settings', frame(SETTINGS, ACK, 0), frame(SETTINGS, ACK, 0)],
    ['settings of a stream', frame(SETTINGS, 0, 1)],
    ['a ping of a stream', frame(PING, 0, 1, eight)],
    ['a goodbye to a stream', frame(GOAWAY, 0, 1, eight)],
    ['a short goodbye', frame(GOAWAY, 0, 0, Buffer.alloc(4))],
    ['a window of a stream that is too large', REQUEST, frame(WINDOW, 0, 1, Buffer.from([0x7f, 255, 255, 255]))],
    ['a window of a stream that stays', REQUEST, frame(WINDOW, 0, 1, Buffer.alloc(4))],
    ['a window of no stream', frame(WINDOW, 0, 1, Buffer.from([0, 0, 0, 9]))],
    ['an unknown frame', frame(77, 0, 1, eight)],
    ['a request without a path', frame(HEADERS, last, 1, GET.subarray(0, 2))],
    ['a goodbye', REQUEST, frame(GOAWAY, 0, 0, eight)],
  ];
  for (const [name, ...steps] of cases) await serve(name, respond, START, ...steps);
  const five = Buffer.concat([POST, Buffer.from([0x0f, 0x0d, 1, 0x35])]);
  await serve('less data than promised', answering((stream) => {
    stream.on('error', (error: any) => console.log('stream', error.code, error.message));
    stream.resume();
  }), START, frame(HEADERS, END_HEADERS, 1, five), frame(DATA, END_STREAM, 1, Buffer.alloc(3)));
}

/** What a client does when a server breaks the rules. */
async function clients() {
  const settings = frame(SETTINGS, 0, 0);
  const cases: [string, Uint8Array][] = [
    ['HTTP/1', Buffer.from('HTTP/1.1 400 Bad Request\r\n\r\n')],
    ['a reset', Buffer.concat([settings, frame(RESET, 0, 1, Buffer.from([0, 0, 0, 11]))])],
    ['a goodbye', Buffer.concat([settings, frame(GOAWAY, 0, 0, Buffer.from([0, 0, 0, 0, 0, 0, 0, 0]))])],
    ['a bad goodbye', Buffer.concat([settings, frame(GOAWAY, 0, 0, Buffer.from([0, 0, 0, 1, 0, 0, 0, 2]))])],
    ['headers without a status', Buffer.concat([settings, frame(HEADERS, END_STREAM | END_HEADERS, 1, Buffer.from([0x84]))])],
    ['an answer', Buffer.concat([settings, frame(HEADERS, END_STREAM | END_HEADERS, 1, Buffer.from([0x88]))])],
  ];
  for (const [name, bytes] of cases) {
    console.log('==', name);
    const server = createServer((socket) => {
      socket.on('error', () => {});
      socket.once('data', () => socket.write(bytes));
    });
    server.listen(0);
    await once(server, 'listening');
    const client = http2.connect(`http://localhost:${(server.address() as AddressInfo).port}`);
    client.on('error', (error: any) => console.log('session', error.code, error.message));
    client.on('goaway', (code, last) => console.log('goaway', code, last));
    const closed = new Promise((resolve) => client.on('close', resolve));
    const request = client.request();
    request.on('error', (error: any) => console.log('request', error.code, error.message));
    request.on('response', (headers, flags) => console.log(headers[':status'], flags));
    request.on('close', () => {
      console.log('closed', request.rstCode);
      client.close();
    });
    request.resume();
    await closed;
    server.close();
  }
}

export async function main() {
  await answers();
  await mistakes();
  await streams();
  await clients();
}
