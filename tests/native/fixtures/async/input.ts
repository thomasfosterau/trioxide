// Promises, async functions, async generators, `for await`, ordering of jobs and timers.

const sleep = (ms: number, value?: unknown) => new Promise((resolve) => setTimeout(resolve, ms, value));
const log = (...a: unknown[]) => console.log(...a);

async function order() {
  log("1 sync");
  setTimeout(() => log("8 timeout"), 0);
  Promise.resolve().then(() => log("4 then")).then(() => log("6 then then"));
  queueMicrotask(() => log("5 microtask"));
  log("2 sync");
  await null;
  log("5b after await");
  await new Promise<void>((r) => r());
  log("6b");
}
async function* ticks(n: number) {
  try {
    for (let i = 0; i < n; i++) { await null; yield i; }
  } finally {
    log("ticks closed");
  }
}
async function failing(): Promise<never> {
  await null;
  throw new RangeError("async failure");
}
class Loader {
  #cache = new Map<string, Promise<string>>();
  load(key: string) {
    let hit = this.#cache.get(key);
    if (!hit) this.#cache.set(key, (hit = this.fetch(key)));
    return hit;
  }
  private async fetch(key: string) { log("fetch", key); await sleep(1); return key.toUpperCase(); }
  async all(...keys: string[]) { return Promise.all(keys.map((k) => this.load(k))); }
}
// Calls whose results replace what they get.
async function verified(response: any, note: string): Promise<any> {
  await sleep(1);
  return response.verified ? response : { ...response, verified: true, note };
}

async function halved(list: any): Promise<any> {
  if (list.length < 2) return list;
  await sleep(0);
  list = list.slice(list.length / 2);
  list = await halved(list);
  return list;
}

async function replacing() {
  let response: any = { status: 200 };
  let note = "first";
  response = await verified(response, note);
  note = String((await verified(response, note)).note);
  let list: any = [1, 2, 3, 4, 5];
  list = await halved(list);
  log(response, note, list);
}

/// Only the first call of a promise's two functions counts, also once it waits for another promise.
async function settling() {
  const outcome = (p: Promise<unknown>) => p.then((v) => ["ok", v], (e) => ["no", String(e)]);
  log(await outcome(new Promise((ok, no) => { ok(1); ok(2); no(3); })));
  log(await outcome(new Promise((ok, no) => { no(1); ok(2); no(3); })));
  log(await outcome(new Promise((ok) => { ok("first"); throw new Error("ignored"); })));
  log(await outcome(new Promise((ok, no) => { ok(sleep(1, "waited for")); no("late"); ok("late"); })));
  const greedy = { then(ok: (v: unknown) => void, no: (e: unknown) => void) { ok("one"); no("two"); ok("three"); throw new Error("four"); } };
  log(await outcome(new Promise((ok, no) => { ok(greedy); no("late"); })));
  let kept: [(v: unknown) => void, (e: unknown) => void][] = [];
  const slow = { then(ok: (v: unknown) => void, no: (e: unknown) => void) { kept.push([ok, no]); } };
  const chained = new Promise((ok, no) => { kept.push([ok, no]); ok(slow); });
  await null;
  kept[0][0]("too late"); kept[0][1]("too late");
  kept[1][0](slow);
  await null;
  kept[1][0]("too late"); kept[1][1]("too late");
  kept[2][1]("third"); kept[2][0]("too late");
  log(kept.length, await outcome(chained));
  class Own<T> extends Promise<T> {}
  log(await outcome(new Own((ok, no) => { ok(1); no(2); })), new Own(() => {}).then() instanceof Own);
  let self: (v: unknown) => void;
  const own: Promise<unknown> = new Promise((ok) => { self = ok; });
  self!(own); self!(1);
  log(await outcome(own));
}

// Everything that waits for one promise goes on in the order in which it began to.
async function waiting() {
  let settle!: (value: unknown) => void;
  const shared = new Promise((resolve) => { settle = resolve; });
  const wait = async (name: string) => log(name, await shared);
  const all = [wait("first"), shared.then((v) => log("second", v)), wait("third"), shared.finally(() => log("fourth"))];
  settle("settled");
  all.push(wait("fifth"), shared.then(() => log("sixth")));
  await Promise.all(all);
  let fail!: (reason: unknown) => void;
  const failing = new Promise((_, reject) => { fail = reject; });
  const caught = async (name: string) => { try { await failing; } catch (error) { log(name, error); } };
  const more = [caught("first"), failing.catch((error) => log("second", error)), caught("third")];
  fail("failed");
  more.push(caught("fourth"));
  await Promise.all(more);
}

export async function main() {
  await settling();
  await waiting();
  await replacing();
  await order();
  await sleep(5);
  for await (const t of ticks(3)) log("tick", t);
  for await (const t of ticks(3)) { if (t === 1) break; }
  for await (const v of [Promise.resolve("p"), "plain"]) log(v);
  try { await failing(); } catch (e) { log(String(e)); } finally { log("finally"); }
  log(await Promise.all([1, sleep(2, "two"), Promise.resolve(3)]));
  log(await Promise.allSettled([Promise.reject(new Error("no")), 1]));
  log(await Promise.race([sleep(20, "slow"), sleep(1, "fast")]));
  log(await Promise.any([Promise.reject(1), sleep(1, "any")]));
  try { await Promise.any([Promise.reject(1), Promise.reject(2)]); } catch (e: any) { log(e.name, e.message, e.errors); }
  const { promise, resolve } = Promise.withResolvers<string>();
  setTimeout(resolve, 1, "resolved outside");
  log(await promise);
  log(await new Loader().all("a", "b", "a"));
  const thenable = { then(ok: (v: string) => void) { log("then called"); ok("thenable"); } };
  log(await (thenable as any));
  log(await Promise.resolve(1).finally(() => 2), await Promise.reject(1).catch((x) => x + 1));
  const g = ticks(5);
  log(await g.next(), await g.return("bye" as any), await g.next());
  const requests = ticks(2);
  log(await Promise.all([requests.next(), requests.next(), requests.next()]));
  log(Promise.resolve(1), Promise.reject(new Error("x")).catch(() => {}), new Promise(() => {}), order.constructor.name);
  const results: number[] = [];
  await Promise.all([3, 1, 2].map(async (n) => { await sleep(n * 3); results.push(n); }));
  log(results);
  const nested = async () => { try { return await failing(); } catch { return "recovered"; } finally { log("nested finally"); } };
  log(await nested());
  let i = 0;
  const id = setInterval(() => { log("interval", ++i); if (i === 3) clearInterval(id); }, 1);
  await sleep(15);
  const cancelled = setTimeout(() => log("never"), 1);
  clearTimeout(cancelled);
  await sleep(3);
  const label: number[] = [];
  outer: for (let a = 0; a < 3; a++) { for (let b = 0; b < 3; b++) { await null; if (b === 1) continue outer; if (a === 2) break outer; label.push(a * 10 + b); } }
  log(label);
  const arrow = async (x = Promise.resolve(3)) => (await x) * 2;
  log(await arrow(), await arrow(Promise.resolve(5)));
  switch (await Promise.resolve("b")) { case "a": log("a"); case "b": log("b"); await null; case "c": log("c"); break; default: log("d"); }
  log((await Promise.resolve({ x: 1 })).x + (await 2), `${await "t"}`, [await 1, await 2], { [await "k"]: await "v" });
}
