// `node:perf_hooks`: histograms, `timerify`, how busy the event loop is, and what `http`, `net` and
// `fetch` report.
import { createServer, get } from "node:http";
import { connect, type AddressInfo } from "node:net";
import hooks, {
  PerformanceObserver, constants, createHistogram, monitorEventLoopDelay, performance,
  type PerformanceResourceTiming, type RecordableHistogram,
} from "node:perf_hooks";

const turn = () => new Promise((resolve) => setImmediate(resolve));
const sleep = (time: number) => new Promise((resolve) => setTimeout(resolve, time));

function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, action());
  } catch (error) {
    const { name: kind, code, message } = error as Error & { code: unknown };
    console.log(name, "threw", kind, code, message);
  }
}

function module() {
  console.log(Object.keys(hooks), constants);
  console.log(performance === globalThis.performance, hooks.PerformanceObserver === globalThis.PerformanceObserver);
  console.log(Object.getOwnPropertyDescriptor(hooks, "constants")?.writable);
}

function fill(histogram: RecordableHistogram, seed: number, count: number, limit: number) {
  let state = seed;
  for (let i = 0; i < count; i++) {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    histogram.record(1 + (state % limit));
  }
}

function histograms() {
  const empty = createHistogram();
  console.log(empty.count, empty.min, empty.max, empty.exceeds, empty.percentiles, empty.percentile(50));
  console.log(Number.isNaN(empty.mean), Number.isNaN(empty.stddev), empty.minBigInt, empty.maxBigInt);

  const some = createHistogram();
  for (const value of [1, 5, 1000, 1001, 123456, Number.MAX_SAFE_INTEGER]) some.record(value);
  some.record(77n);
  console.log(some, some.toJSON(), JSON.stringify(some));
  console.log(some.percentilesBigInt, some.percentiles === some.percentiles, some.countBigInt, some.exceedsBigInt);
  console.log(some.percentile(1), some.percentile(33.3), some.percentileBigInt(99.9), some.percentile(100));
  console.log({ deep: { some } }, { deep: { deeper: { some } } });

  for (const options of [
    { figures: 1 }, { figures: 5 }, { lowest: 10, highest: 1000, figures: 1 }, { lowest: 1000, highest: 1_000_000 },
    { lowest: 3n, highest: 50_000n, figures: 2 }, { highest: 2 },
  ]) {
    const histogram = createHistogram(options);
    fill(histogram, 42, 500, 60_000);
    console.log(options, histogram);
    histogram.reset();
    console.log(histogram.count, histogram.exceeds, histogram.max);
  }

  const one = createHistogram();
  const other = createHistogram({ figures: 2 });
  fill(one, 1, 100, 5000);
  fill(other, 2, 100, 90_000);
  one.add(other);
  console.log(one, other.count);
  one.recordDelta();
  console.log(one.count);
  one.recordDelta();
  console.log(one.count);

  const copy = structuredClone(some);
  copy.record(9);
  console.log(some.count, copy.count, copy.constructor.name, copy);
  console.log(Object.getOwnPropertyNames(some), Object.keys(some));

  const loose = createHistogram as any;
  attempt("options", () => loose(1));
  attempt("lowest", () => loose({ lowest: 0 }));
  attempt("lowest type", () => loose({ lowest: "1" }));
  attempt("highest", () => loose({ lowest: 10, highest: 19 }));
  attempt("highest bigint", () => loose({ lowest: 10n, highest: 19n }));
  attempt("figures", () => loose({ figures: 6 }));
  attempt("record", () => loose().record(0));
  attempt("record text", () => loose().record("1"));
  attempt("record part", () => loose().record(1.5));
  attempt("record bigint", () => loose().record(0n));
  attempt("record huge", () => loose().record(2n ** 64n));
  attempt("percentile", () => loose().percentile(0));
  attempt("percentile over", () => loose().percentile(101));
  attempt("percentile text", () => loose().percentile("1"));
  attempt("add", () => loose().add({}));
  attempt("this", () => Object.getPrototypeOf(loose()).record.call({}, 1));
  attempt("constructor", () => new (some.constructor as any)());
}

async function functions() {
  const entries: any[] = [];
  const observer = new PerformanceObserver((list) => entries.push(...list.getEntries()));
  observer.observe({ entryTypes: ["function"] });
  const histogram = createHistogram();
  const add = performance.timerify(function add(this: unknown, a: number, b: number) {
    return [this, a + b];
  }, { histogram });
  console.log(add.name, add.length, Object.getOwnPropertyDescriptors(add));
  console.log(add.call("this", 1, 2), histogram.count);
  class Point {
    constructor(public x: number) {}
  }
  const TimedPoint = performance.timerify(Point);
  const point = new TimedPoint(3);
  console.log(point, point instanceof Point);
  const wait = performance.timerify(async function wait(value: string) {
    await sleep(5);
    return value;
  });
  console.log(await wait("done"));
  const fail = performance.timerify(function fail() {
    throw new Error("failed");
  });
  attempt("fail", fail);
  await turn();
  await turn();
  for (const entry of entries) {
    const { name, entryType, startTime, duration, detail } = entry;
    console.log(name, entryType, startTime > 0, duration > 0, detail, entry[0], Object.keys(entry.toJSON()));
    console.log(entry.constructor.name, Object.prototype.toString.call(entry));
  }
  console.log(performance.getEntriesByType("function").length);
  observer.disconnect();
  const loose = performance.timerify as any;
  attempt("fn", () => loose(1));
  attempt("options", () => loose(fail, 1));
  attempt("histogram", () => loose(fail, { histogram: {} }));
}

async function eventLoop() {
  await sleep(1);
  const { nodeTiming } = performance;
  console.log(nodeTiming.loopStart > 0, nodeTiming.loopExit, nodeTiming.idleTime > 0);
  const before = performance.eventLoopUtilization();
  await sleep(40);
  const idle = performance.eventLoopUtilization(before);
  console.log(idle.idle > 25, idle.utilization < 0.4);
  const middle = performance.eventLoopUtilization();
  const start = performance.now();
  while (performance.now() - start < 40);
  const busy = performance.eventLoopUtilization(middle);
  console.log(busy.active >= 39, busy.utilization > 0.8, Object.keys(busy));
  const between = performance.eventLoopUtilization(middle, before);
  console.log(between.idle === middle.idle - before.idle, between.active === middle.active - before.active);

  const delay = monitorEventLoopDelay({ resolution: 5 });
  console.log(delay.constructor.name, delay.count, delay.percentiles, delay.enable(), delay.enable());
  await sleep(30);
  const again = performance.now();
  while (performance.now() - again < 30);
  await sleep(15);
  console.log(delay.disable(), delay.disable(), delay.count > 2, delay.max >= 25e6, delay.min > 0);
  const { count } = delay;
  await sleep(15);
  console.log(delay.count === count, "record" in delay);
  attempt("resolution", () => monitorEventLoopDelay({ resolution: 0 }));
  attempt("no options", () => monitorEventLoopDelay(null as any));
  attempt("this", () => (delay as any).enable.call({}));
}

async function network() {
  const server = createServer((request, response) => {
    if (request.url === "/moved") response.writeHead(302, { location: "/there" }).end();
    else if (request.url === "/none") response.writeHead(204).end();
    else response.setHeader("x-test", "yes").end("some text");
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const origin = `http://127.0.0.1:${port}`;
  const hide = (text: string) => text.replaceAll(String(port), "PORT");
  const entries: any[] = [];
  const observer = new PerformanceObserver((list) => entries.push(...list.getEntries()));
  observer.observe({ entryTypes: ["http", "net", "resource"] });

  await new Promise<void>((resolve) => {
    get(`${origin}/client`, { agent: false }, (response) => response.resume().on("end", resolve));
  });
  await new Promise<void>((resolve) => {
    const socket = connect(port, "127.0.0.1", () => socket.end());
    socket.resume().on("close", () => resolve());
  });
  await sleep(10);
  const kind = ({ name, entryType }: any) => `${entryType} ${name}`;
  entries.sort((one, other) => (kind(one) < kind(other) ? -1 : 1));
  for (const { name, entryType, startTime, duration, detail } of entries.splice(0)) {
    const { req, res } = detail;
    console.log(entryType, name, startTime > 0, duration > 0, Object.keys(detail));
    if (req === undefined) console.log(detail.host, detail.port === port);
    else console.log(hide(JSON.stringify(req)), res.statusCode, res.statusMessage, res.headers["x-test"]);
  }

  for (const path of ["/text", "/moved", "/none"]) {
    const response = await fetch(origin + path);
    console.log(response.status, await response.text());
  }
  await fetch("data:text/plain,text").then((response) => response.text());
  await fetch("http://127.0.0.1:1/").catch((error) => console.log(error.message));
  await sleep(10);
  observer.disconnect();
  const resources = performance.getEntriesByType("resource") as unknown as PerformanceResourceTiming[];
  console.log(resources.length, entries.filter(({ entryType }) => entryType === "resource").length);
  for (const it of resources) {
    console.log(hide(it.name), it.initiatorType, it.encodedBodySize, it.decodedBodySize, it.transferSize);
    console.log((it as any).responseStatus, (it as any).nextHopProtocol, JSON.stringify((it as any).deliveryType));
    console.log(it.redirectStart === 0 ? "direct" : it.redirectStart === it.startTime && it.redirectEnd === it.fetchStart);
    const times = [it.startTime, it.fetchStart, it.connectStart, it.requestStart, it.responseStart, it.responseEnd];
    console.log(times.every((time, index) => index === 0 || time >= times[index - 1]!), it.duration > 0);
  }
  server.closeAllConnections();
  server.close();
}

export async function main() {
  module();
  histograms();
  await functions();
  await eventLoop();
  await network();
}
