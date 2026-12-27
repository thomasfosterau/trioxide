import EventEmitter, { captureRejectionSymbol } from "node:events";

// What the constructor gives emitters, which usually goes in one step.
const log: unknown[] = [];

function show(name: string, emitter: any) {
  const names = Reflect.ownKeys(emitter).map(String);
  const shapeMode = emitter[Reflect.ownKeys(emitter).find((key) => String(key) === "Symbol(shapeMode)") as symbol];
  console.log(name, names.join(), shapeMode, emitter._eventsCount, emitter._maxListeners, Object.keys(emitter._events ?? {}));
}

function attempt(run: () => unknown) {
  try {
    return run();
  } catch (error) {
    return (error as Error).message;
  }
}

export function main() {
  const start = EventEmitter as any;
  for (let round = 0; round < 3; round++) {
    show("plain", new EventEmitter());
    show("capturing", new EventEmitter({ captureRejections: true }));
    show("undefined", new EventEmitter(undefined));

    // The emitter that others inherit from has listeners, which aren't theirs.
    const parent = new EventEmitter().on("x", () => log.push("parent"));
    parent.setMaxListeners(3);
    const child = Object.create(parent);
    start.call(child);
    child.on("y", () => log.push("child"));
    parent.emit("x");
    child.emit("x");
    child.emit("y");
    show("child", child);
    show("parent", parent);

    // Started twice: what it has stays.
    const twice: any = new EventEmitter().on("x", () => log.push("twice"));
    start.call(twice);
    twice.emit("x");
    const bounded: any = Object.assign(Object.create(EventEmitter.prototype), { _maxListeners: 0 });
    start.call(bounded);
    show("bounded", bounded);
    show("twice", twice);

    // Some of its properties are there already.
    const partly: any = Object.create(EventEmitter.prototype, {
      _maxListeners: { value: 7, writable: true, enumerable: true, configurable: true },
    });
    start.call(partly);
    show("partly", partly);

    const own: any = { other: round, on: EventEmitter.prototype.on, emit: EventEmitter.prototype.emit };
    start.call(own);
    own.on("x", () => log.push("own"));
    own.emit("x");
    show("own", own);

    const called = () => 0;
    start.call(called);
    show("function", called);
    const list: any = [1, 2];
    start.call(list);
    show("list", list);

    // The order of what a proxy and accessors see.
    const seen: string[] = [];
    const watched = new Proxy(Object.create(EventEmitter.prototype), {
      get(target, name, receiver) {
        seen.push(`get ${String(name)}`);
        return Reflect.get(target, name, receiver);
      },
      set(target, name, value, receiver) {
        seen.push(`set ${String(name)}`);
        return Reflect.set(target, name, value, receiver);
      },
    });
    start.call(watched);
    const base = Object.create(EventEmitter.prototype, {
      _eventsCount: { get: () => 5, set: (value) => seen.push(`count ${value}`) },
      _maxListeners: { get: () => (seen.push("most"), 4), set: (value) => seen.push(`most ${value}`) },
    });
    const accessed = Object.create(base);
    start.call(accessed);
    show("accessed", accessed);
    console.log(seen.join("; "));

    console.log(attempt(() => start.call(Object.freeze(Object.create(EventEmitter.prototype)))));
    console.log(attempt(() => start.call(Object.preventExtensions({}))));
    console.log(attempt(() => start.call(undefined)));

    class Named extends EventEmitter {
      name = `n${round}`;
      ready = this.on("ready", () => log.push(this.name));
    }
    const named = new Named();
    named.emit("ready");
    show("class", named);

    // Listeners that come and go.
    const busy: any = new EventEmitter();
    const first = () => log.push("first");
    const second = () => log.push("second");
    busy.on("a", first).on("b", second).once("c", first).once("d", second);
    show("busy", busy);
    busy.emit("d");
    busy.emit("c");
    show("busy", busy);
    busy.off("a", first).on("a", second).off("b", second);
    show("busy", busy);
    busy.emit("a");
    busy.off("a", second);
    show("busy", busy);
    const once = new EventEmitter().once("x", first).listeners("x")[0] === first;
    const raw: any = new EventEmitter().once("x", first).rawListeners("x")[0];
    console.log(once, raw.name, raw.length, raw.listener === first, Reflect.ownKeys(raw).join());
  }

  // A prototype whose emitters are to take part in all this later.
  const before = (EventEmitter as any).captureRejections;
  (EventEmitter as any).captureRejections = true;
  const capturing: any = new EventEmitter();
  capturing[captureRejectionSymbol] = (error: Error) => log.push(error.message);
  (EventEmitter as any).captureRejections = before;
  show("all capture", capturing);
  (EventEmitter.prototype as any)._maxListeners = 12;
  console.log(new EventEmitter().getMaxListeners(), (new EventEmitter() as any)._maxListeners);
  (EventEmitter.prototype as any)._maxListeners = undefined;
  console.log(new EventEmitter().getMaxListeners(), (new EventEmitter() as any)._maxListeners);
  Object.defineProperty(EventEmitter.prototype, "_eventsCount", { value: 0, writable: false, configurable: true });
  console.log(attempt(() => new EventEmitter()));
  console.log(log.join());
}
