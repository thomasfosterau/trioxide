// `performance` and the classes around it: marks, measures, the timeline and its observers.

const turn = () => new Promise((resolve) => setImmediate(resolve));

function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, action());
  } catch (error) {
    const { name: kind, code, message } = error as Error & { code: unknown };
    console.log(name, "threw", kind, code, message);
  }
}

function describe(target: object) {
  const properties = Object.entries(Object.getOwnPropertyDescriptors(target)).sort();
  for (const [key, { get, value, ...rest }] of properties) {
    const kind = get ? "getter" : typeof value;
    console.log(" ", key, kind, typeof value === "function" ? value.length : "", JSON.stringify(rest));
  }
}

function shapes() {
  for (const Class of [
    Performance, PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformanceObserver,
    PerformanceObserverEntryList, PerformanceResourceTiming,
  ]) {
    console.log(Class.name, Class.length, Object.getPrototypeOf(Class).name);
    describe(Class.prototype);
    console.log(Object.prototype.toString.call(Class.prototype));
  }
  const names = ["Performance", "PerformanceEntry", "PerformanceObserver"];
  for (const name of names) console.log(name, Object.getOwnPropertyDescriptor(globalThis, name)?.enumerable);
  console.log(Object.keys(globalThis).includes("performance"));
  console.log(performance instanceof Performance, performance instanceof EventTarget, String(performance));
  console.log(PerformanceObserver.supportedEntryTypes, Object.isFrozen(PerformanceObserver.supportedEntryTypes));
}

function clock() {
  const before = performance.now();
  const { now } = performance;
  attempt("detached now", () => now());
  console.log(performance.now() >= before, before > 0);
  const offset = Date.now() - (performance.timeOrigin + performance.now());
  console.log(Math.abs(offset) < 50, typeof performance.timeOrigin);
  console.log(Object.keys(performance.toJSON()));
  const { nodeTiming } = performance as unknown as { nodeTiming: PerformanceEntry & Record<string, number> };
  console.log(nodeTiming.name, nodeTiming.entryType, nodeTiming.startTime, nodeTiming instanceof PerformanceEntry);
  console.log(Object.keys(nodeTiming), Object.keys(nodeTiming.toJSON()));
  console.log(nodeTiming.duration > 0, nodeTiming.bootstrapComplete! > 0, nodeTiming.loopExit);
}

function marks() {
  const detail = { list: [1, 2], when: new Date(0) };
  const mark = performance.mark("one", { startTime: 10, detail });
  detail.list.push(3);
  console.log(mark, mark.toJSON(), JSON.stringify(mark), mark.detail === detail);
  console.log({ deep: { mark } }, { deep: { deeper: { mark } } }, String(mark));
  console.log(performance.mark("two", { startTime: 25.5 }));
  console.log(performance.mark("one", { startTime: 20 }).startTime, performance.mark("now").startTime > 0);
  console.log(performance.measure("both", "one", "two"));
  console.log(performance.measure("from the start", undefined, "one"));
  console.log(performance.measure("options", { start: "one", duration: 7, detail: "text" }));
  console.log(performance.measure("backwards", { end: "two", duration: 5 }));
  console.log(performance.measure("times", { start: 1, end: 4.5 }));
  console.log(performance.measure("to now", { start: 0 }).duration > 0, performance.measure("ever").startTime);
  console.log(performance.measure("only a detail", { detail: 1 }).detail);

  const show = (entries: PerformanceEntry[]) => entries.map(({ name, entryType }) => `${entryType} ${name}`).join();
  const isKnown = ({ name }: PerformanceEntry) => !["now", "to now"].includes(name);
  console.log(show(performance.getEntries().filter(isKnown)));
  console.log(show(performance.getEntriesByName("one")), show(performance.getEntriesByName("one", "measure")));
  console.log(show(performance.getEntriesByType("mark").filter(isKnown)));
  console.log(performance.getEntriesByType("unknown"), performance.getEntriesByType("function"));
  performance.clearMarks("one");
  attempt("cleared", () => performance.measure("gone", "one"));
  performance.clearMeasures("both");
  console.log(show(performance.getEntries().filter(isKnown)));
  performance.clearMarks();
  performance.clearMeasures();
  performance.clearResourceTimings();
  console.log(performance.getEntries());

  const own = new PerformanceMark("own", { startTime: 3 });
  console.log(own, performance.getEntries().length, performance.measure("to own", { start: 1, end: "own" }).duration);
  performance.clearMarks();
  performance.clearMeasures();
}

function mistakes() {
  const loose = performance as any;
  attempt("no name", () => loose.mark());
  attempt("symbol", () => loose.mark(Symbol("name")));
  attempt("options", () => loose.mark("name", 1));
  attempt("no options", () => loose.mark("name", null).entryType);
  attempt("start", () => loose.mark("name", { startTime: "1" }));
  attempt("negative", () => loose.mark("name", { startTime: -1 }));
  attempt("reserved", () => loose.mark("nodeStart"));
  attempt("clear reserved", () => loose.clearMarks("loopStart"));
  attempt("detail", () => loose.mark("name", { detail: Symbol("detail") }));
  attempt("measure", () => loose.measure());
  attempt("measure name", () => loose.measure(1));
  attempt("unknown mark", () => loose.measure("name", "nothing"));
  attempt("negative time", () => loose.measure("name", { start: -2 }));
  attempt("both ends", () => loose.measure("name", { start: 1 }, "end"));
  attempt("too much", () => loose.measure("name", { start: 1, end: 2, duration: 3 }));
  attempt("milestone", () => loose.measure("name", "nodeStart").duration > 0);
  attempt("entries", () => loose.getEntriesByName());
  attempt("types", () => loose.getEntriesByType());
  attempt("size", () => loose.setResourceTimingBufferSize());
  for (const Class of [Performance, PerformanceEntry, PerformanceMeasure, PerformanceObserverEntryList] as any[]) {
    attempt(Class.name, () => new Class());
  }
  attempt("resource", () => new (PerformanceResourceTiming as any)());
  attempt("mark", () => new (PerformanceMark as any)());
  attempt("getter", () => (PerformanceEntry.prototype as any).name);
  attempt("mark getter", () => (PerformanceMark.prototype as any).detail);
  attempt("measure getter", () => (PerformanceMeasure.prototype as any).detail);
  attempt("resource getter", () => (PerformanceResourceTiming.prototype as any).fetchStart);
  attempt("callback", () => new (PerformanceObserver as any)());
  const observer = new PerformanceObserver(() => {}) as any;
  attempt("nothing", () => observer.observe());
  attempt("not an object", () => observer.observe(1));
  attempt("both", () => observer.observe({ entryTypes: ["mark"], type: "mark" }));
  attempt("not a list", () => observer.observe({ entryTypes: "mark" }));
  observer.disconnect();
  observer.observe({ type: "mark" });
  attempt("multiple", () => observer.observe({ entryTypes: ["mark"] }));
  observer.disconnect();
  observer.observe({ entryTypes: ["mark"] });
  attempt("single", () => observer.observe({ type: "mark" }));
  observer.disconnect();
  performance.clearMarks();
  performance.clearMeasures();
}

async function observers() {
  const observer = new PerformanceObserver(function (this: unknown, list, own) {
    console.log("observed", list.getEntries().map(({ name }) => name), own === observer, this === undefined);
    console.log(list.getEntriesByType("mark").length, list.getEntriesByName("b").length);
    console.log(list.getEntriesByName("b", "measure").length, list);
    attempt("list", () => (list as any).getEntriesByName());
  });
  console.log(observer);
  observer.observe({ entryTypes: ["mark", "measure", "unknown"] });
  performance.mark("b", { startTime: 5 });
  performance.mark("a", { startTime: 2 });
  console.log(observer);
  performance.measure("b", { start: 1, end: 2 });
  await turn();
  performance.mark("c", { startTime: 1 });
  console.log(observer.takeRecords(), observer.takeRecords());
  await turn();
  observer.disconnect();
  performance.mark("unseen", { startTime: 7 });
  await turn();

  const late = new PerformanceObserver((list) => console.log("buffered", list.getEntries().map(({ name }) => name)));
  late.observe({ type: "mark", buffered: true });
  late.observe({ type: "measure" });
  performance.measure("later", { start: 100, end: 101 });
  await turn();
  late.observe({ type: "unknown" } as any);
  console.log(late);
  late.disconnect();
  const none = new PerformanceObserver(() => {});
  none.observe({ entryTypes: [] });
  console.log(none);
  performance.clearMarks();
  performance.clearMeasures();
}

/** What `fetch` calls, which Node has for all. */
async function resources() {
  const { markResourceTiming } = performance as any;
  const timing = (startTime: number) => ({
    startTime,
    redirectStartTime: 0,
    redirectEndTime: 0,
    postRedirectStartTime: startTime,
    finalServiceWorkerStartTime: 0,
    finalNetworkRequestStartTime: startTime + 1,
    finalNetworkResponseStartTime: startTime + 2,
    endTime: startTime + 5,
    encodedBodySize: 20,
    decodedBodySize: 40,
    finalConnectionTimingInfo: null,
  });
  const add = (at: number) => markResourceTiming(timing(at), `http://localhost/${at}`, "fetch", globalThis, "", {}, 200);
  const count = () => performance.getEntriesByType("resource").length;
  const entry = add(1);
  console.log(entry, entry.name, JSON.stringify(entry), entry.duration, entry.transferSize);
  const events: string[] = [];
  performance.onresourcetimingbufferfull = (event) => {
    events.push(event.type);
  };
  console.log(typeof performance.onresourcetimingbufferfull);
  performance.setResourceTimingBufferSize(2);
  for (let i = 2; i < 6; i++) add(i);
  console.log(count(), events);
  await turn();
  console.log(count(), events);
  performance.addEventListener("resourcetimingbufferfull", () => performance.clearResourceTimings(), { once: true });
  for (let i = 8; i < 10; i++) add(i);
  await turn();
  console.log(count(), performance.getEntriesByType("resource").map(({ name }) => name));
  performance.onresourcetimingbufferfull = null;
  performance.clearResourceTimings("http://localhost/9");
  console.log(count());
}

export async function main() {
  shapes();
  clock();
  marks();
  mistakes();
  await observers();
  await resources();
}
