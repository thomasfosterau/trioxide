// EventTarget, Event, AbortController, AbortSignal and DOMException, as Node has them.
function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    const { name, message, code } = error as DOMException;
    console.log(`${name}: ${message} (${code})`);
  }
}

const tag = (value: unknown): string => Object.prototype.toString.call(value);
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const loose = <T>(value: unknown): T => value as T;

/** An event without its time. */
function shown(event: Event): string {
  return String((event as never)[Symbol.for('nodejs.util.inspect.custom')] !== undefined) + event.type;
}

function events(): void {
  const target = new EventTarget();
  const event = new Event('x', { cancelable: true });
  console.log(event.target, event.currentTarget, event.srcElement, event.eventPhase, event.composedPath());
  console.log(event.returnValue, event.cancelBubble, event.bubbles, event.composed, event.isTrusted, event.timeStamp > 0);
  target.addEventListener('x', function (this: unknown, inner) {
    console.log(this === target, inner.target === target, inner.currentTarget === target, inner.eventPhase);
    console.log(inner.composedPath().length);
    inner.preventDefault();
    console.log(inner.defaultPrevented);
    attempt(() => target.dispatchEvent(inner));
  }, { passive: true });
  console.log(target.dispatchEvent(event), event.target === target, event.currentTarget, event.eventPhase);
  console.log(target.dispatchEvent(new Event('x')));

  const order: string[] = [];
  const twice = () => order.push('twice');
  target.addEventListener('p', () => order.push('once'), { once: true });
  target.addEventListener('p', twice);
  target.addEventListener('p', twice);
  target.addEventListener('p', twice, true);
  target.addEventListener('p', {
    handleEvent(inner) {
      order.push('object');
      if (order.length > 6) inner.stopImmediatePropagation();
    },
  });
  target.addEventListener('p', {} as EventListenerObject);
  target.addEventListener('p', () => {
    order.push('last');
    target.addEventListener('p', () => order.push('added'));
  });
  target.dispatchEvent(new Event('p'));
  target.removeEventListener('p', twice, { capture: true });
  target.dispatchEvent(new Event('p'));
  console.log(order.join());

  const custom = new CustomEvent('c', { detail: { a: 1 }, bubbles: true });
  console.log(custom.detail, custom.bubbles, custom instanceof Event, new CustomEvent('c').detail, shown(custom));
  custom.initEvent('renamed', false, true);
  console.log(custom.type, custom.bubbles, custom.cancelable);
  custom.stopPropagation();
  console.log(custom.cancelBubble, Event.AT_TARGET);

  class Store extends EventTarget {
    value = 0;
    set(value: number): void {
      this.value = value;
      this.dispatchEvent(new Changed(value));
    }
  }
  class Changed extends Event {
    constructor(readonly value: number) {
      super('changed');
    }
  }
  const store = new Store();
  store.addEventListener('changed', (inner) => console.log((inner as Changed).value, inner.target === store));
  store.set(5);
  console.log(store, target, [[[target]]], tag(target), tag(event), tag(custom));

  attempt(() => new Event(...loose<[string]>([])));
  attempt(() => new Event('x', loose(1)));
  attempt(() => new Event(loose(Symbol())));
  attempt(() => loose<(type: string) => void>(Event)('x'));
  attempt(() => target.addEventListener(...loose<[string, null]>(['x'])));
  attempt(() => target.addEventListener('x', loose(1)));
  attempt(() => target.addEventListener('x', loose('a string that is long enough to be cut')));
  attempt(() => target.addEventListener('x', () => {}, loose('s')));
  attempt(() => target.addEventListener('x', () => {}, { signal: loose(1) }));
  attempt(() => target.dispatchEvent(loose({})));
  attempt(() => target.dispatchEvent(loose(null)));
  attempt(() => target.dispatchEvent(loose(events)));
  attempt(() => EventTarget.prototype.addEventListener.call(loose({}), 'x', () => {}));
  attempt(() => Event.prototype.type);
}

async function aborting(): Promise<void> {
  const controller = new AbortController();
  const { signal } = controller;
  console.log(controller, signal, signal.reason, tag(controller), tag(signal), signal instanceof EventTarget);
  const order: string[] = [];
  signal.addEventListener('abort', (event) => order.push(`first ${event.type} ${event.isTrusted} ${signal.aborted}`));
  signal.onabort = () => order.push('replaced');
  signal.addEventListener('abort', () => order.push('last'));
  signal.onabort = () => order.push('handler');
  const target = new EventTarget();
  target.addEventListener('x', () => order.push('removed'), { signal });
  target.dispatchEvent(new Event('x'));
  const both = AbortSignal.any([signal, new AbortController().signal]);
  const nested = AbortSignal.any([both, signal]);
  both.onabort = () => order.push(`both ${both.reason === signal.reason}`);
  nested.onabort = () => order.push(`nested ${nested.reason === signal.reason}`);
  attempt(() => signal.throwIfAborted());
  controller.abort();
  controller.abort('again');
  target.dispatchEvent(new Event('x'));
  target.addEventListener('x', () => order.push('never'), { signal });
  target.dispatchEvent(new Event('x'));
  console.log(order);
  console.log(controller, typeof signal.onabort);
  signal.onabort = null;
  console.log(signal.onabort, signal.reason.name, signal.reason.message, signal.reason.code);
  attempt(() => signal.throwIfAborted());
  console.log(AbortSignal.any([signal]).reason === signal.reason, AbortSignal.any([]));
  console.log(AbortSignal.abort('why').reason, AbortSignal.abort(), AbortSignal.abort().reason.name);

  attempt(() => new (loose<new () => unknown>(AbortSignal))());
  attempt(() => AbortSignal.timeout(-1));
  attempt(() => AbortSignal.timeout(1.5));
  attempt(() => AbortSignal.timeout(loose('x')));
  attempt(() => AbortSignal.any(loose(1)));
  attempt(() => AbortSignal.any(loose([1])));
  attempt(() => AbortSignal.prototype.aborted);

  const timeout = AbortSignal.timeout(5);
  const either = AbortSignal.any([timeout, new AbortController().signal]);
  either.addEventListener('abort', () => console.log('timed out', either.reason.name, either.reason.message, either.reason.code));
  await sleep(40);
  console.log(timeout.aborted);

  /** A task that can be cancelled, as programs write them. */
  const work = (abort: AbortSignal) =>
    new Promise<string>((resolve, reject) => {
      const timer = setTimeout(resolve, 1000, 'finished');
      abort.addEventListener('abort', () => {
        clearTimeout(timer);
        reject(abort.reason);
      }, { once: true });
    });
  const canceller = new AbortController();
  setTimeout(() => canceller.abort(new Error('stop')), 5);
  await work(canceller.signal).catch((error) => console.log(error.message));
}

function exceptions(): void {
  const error = new DOMException('m', 'AbortError');
  console.log(error.code, error.name, error.message, String(error), error instanceof Error, tag(error));
  console.log(Object.getOwnPropertyNames(error), DOMException.ABORT_ERR, error.DATA_CLONE_ERR, Object.keys(error));
  console.log(new DOMException().name, new DOMException('q', 'Unknown').code, new DOMException('q', 'X').stack!.split('\n')[0]);
  console.log(new DOMException('m', loose({ name: 'N', cause: 3 })).cause);
  console.log(error);
  attempt(() => loose<() => void>(DOMException)());
  attempt(() => structuredClone(Symbol('s')));
  for (const text of ['a', 'ab*', 'abcde', 'a==', 'ab=c', '*', 'ab===', 'abc==', '====', 'ab= =', 'YWJj']) attempt(() => atob(text));
  try {
    btoa('\u{100}');
  } catch (caught) {
    console.log(caught instanceof DOMException, (caught as DOMException).code);
  }
  try {
    new Event(...loose<[string]>([]));
  } catch (caught) {
    console.log((caught as Error).stack!.split('\n')[0], Object.keys(caught as Error));
  }
}

export async function main(): Promise<void> {
  events();
  await aborting();
  exceptions();
}
