// @ts-nocheck
// What each function of `node:events` does, also when it's called wrongly.

import EventEmitter, { once, on, getEventListeners, addAbortListener, setMaxListeners, getMaxListeners, errorMonitor, listenerCount, captureRejectionSymbol } from 'node:events';
import * as ns from 'node:events';

export async function main(): Promise<void> {
  const log = (...a) => console.log(...a);
  const attempt = (name, f) => { try {
    log(name, f());
  }
  catch (e) {
    log(name, 'threw', e.name, e.code, e.message, String(e.cause));
  } };
  log(Object.keys(ns).sort().join());
  for (const k of Object.getOwnPropertyNames(EventEmitter.prototype)) {
    const v = EventEmitter.prototype[k];
    log(k, typeof v, v?.name, v?.length, Object.getOwnPropertyDescriptor(EventEmitter.prototype, k).enumerable);
  }
  for (const k of ['once', 'on', 'getEventListeners', 'getMaxListeners', 'listenerCount', 'init', 'setMaxListeners', 'addAbortListener'])
    log(k, EventEmitter[k].name, EventEmitter[k].length);
  log(EventEmitter.name, EventEmitter.length, EventEmitter.EventEmitter === EventEmitter, EventEmitter.prototype.on === EventEmitter.prototype.addListener);
  const e = new EventEmitter();
  log(e.emit('x'), e.on('x', function (...a) { log('x', this === e, a); }) === e, e.emit('x', 1, 2), e.emit('x'));
  e.once('newListener', (n, l) => log('new', n, l.name));
  e.once('y', function yy() { log('y'); });
  log(e.rawListeners('y'), e.listeners('y'), e.eventNames(), e.listenerCount('y'));
  e.emit('y');
  e.emit('y');
  log(e.eventNames());
  e.on('removeListener', (n, l) => log('removed', String(n), l.name));
  function a() { log('a'); }
  function b() { log('b'); }
  function c() { log('c'); }
  e.on('z', a).on('z', b).prependListener('z', c).prependOnceListener('z', a);
  log(e.listenerCount('z'), e.listenerCount('z', a));
  e.emit('z');
  e.off('z', a);
  e.emit('z');
  e.off('z', c);
  e.off('z', c);
  log(e.listeners('z'));
  e.on('z', a).on('z', a).on(errorMonitor, a);
  e.removeAllListeners('z');
  log(e.eventNames());
  e.removeAllListeners();
  log(e.eventNames(), e._eventsCount);
  attempt('emit error', () => e.emit('error', new RangeError('no')));
  attempt('emit error', () => e.emit('error', { a: 1 }));
  attempt('emit error', () => e.emit('error', 'text'));
  attempt('emit error', () => e.emit('error'));
  attempt('listener', () => e.on('a', 5));
  attempt('listener', () => e.once('a'));
  attempt('off', () => e.off('a', null));
  attempt('max', () => e.setMaxListeners(-1));
  attempt('max', () => e.setMaxListeners('1'));
  attempt('max', () => e.setMaxListeners(3).getMaxListeners());
  attempt('default', () => { EventEmitter.defaultMaxListeners = -3; });
  attempt('default', () => EventEmitter.defaultMaxListeners);
  attempt('capture', () => { EventEmitter.captureRejections = 1; });
  attempt('capture', () => new EventEmitter({ captureRejections: 'yes' }));
  attempt('getMax', () => getMaxListeners(new EventTarget()));
  attempt('getMax', () => getMaxListeners({}));
  attempt('getMax', () => getMaxListeners(e));
  attempt('getL', () => getEventListeners({}, 'x'));
  attempt('count', () => listenerCount(e, 'x'));
  setMaxListeners(4, e);
  log(e.getMaxListeners());
  class Sub extends EventEmitter {
    constructor() { super(); this.own = 1; }
  }
  const s = new Sub();
  log(s, s instanceof EventEmitter, Object.keys(s));
  function Old() { EventEmitter.call(this); }
  Object.setPrototypeOf(Old.prototype, EventEmitter.prototype);
  const o = new Old();
  log(o);
  o.on('q', () => log('q'));
  o.emit('q');
  attempt('plain call', () => { EventEmitter(); });
  const cap = new EventEmitter({ captureRejections: true });
  cap.on('t', async (v) => { throw new Error('async ' + v); });
  cap.on('error', (x) => log('caught', x.message));
  cap.emit('t', 7);
  const cap2 = new EventEmitter({ captureRejections: true });
  cap2[captureRejectionSymbol] = (...a) => log('symbol', a.map(String));
  cap2.on('t', async () => { throw new Error('s'); });
  cap2.emit('t', 1, 2);
  await new Promise((r) => setTimeout(r, 5));
  // once
  setTimeout(() => e.emit('later', 1, 2), 1);
  log(await once(e, 'later'));
  const tryAsync = async (name, f) => { try {
    log(name, await f());
  }
  catch (x) {
    log(name, 'rejected', x?.name, x?.code, x?.message, String(x?.cause), x?.constructor?.name);
  } };
  setTimeout(() => e.emit('error', new Error('bad')), 1);
  await tryAsync('once error', () => once(e, 'later'));
  log(e.listenerCount('later'), e.listenerCount('error'));
  setTimeout(() => e.emit('error', 5), 1);
  await tryAsync('once error itself', () => once(e, 'error'));
  const ac = new AbortController();
  setTimeout(() => ac.abort('why'), 1);
  await tryAsync('once abort', () => once(e, 'later', { signal: ac.signal }));
  log(getEventListeners(ac.signal, 'abort').length);
  await tryAsync('once aborted', () => once(e, 'later', { signal: ac.signal }));
  await tryAsync('once bad', () => once(e, 'later', { signal: {} }));
  await tryAsync('once bad', () => once({}, 'later'));
  await tryAsync('once bad', () => once(e, 'x', null));
  const target = new EventTarget();
  setTimeout(() => target.dispatchEvent(new Event('go')), 1);
  log((await once(target, 'go'))[0].type);
  // on
  const it = on(e, 'n', { close: ['end'] });
  e.emit('n', 1);
  e.emit('n', 2, 3);
  setTimeout(() => { e.emit('n', 4); e.emit('end'); }, 1);
  for await (const v of it)
    log('on', v);
  log(e.listenerCount('n'), e.listenerCount('end'), Object.keys(it), await it.next());
  const it2 = on(e, 'n');
  e.emit('n', 1);
  setTimeout(() => e.emit('error', new Error('E')), 1);
  await tryAsync('on error', async () => { for await (const v of it2)
    log('it2', v); });
  const it3 = on(e, 'n');
  e.emit('n', 9);
  e.emit('error', new Error('E3'));
  log(await it3.next());
  await tryAsync('it3', () => it3.next());
  log(await it3.next());
  const ac2 = new AbortController();
  const it4 = on(e, 'n', { signal: ac2.signal });
  setTimeout(() => ac2.abort(), 1);
  await tryAsync('on abort', () => it4.next());
  attempt('on aborted', () => on(e, 'n', { signal: ac2.signal }));
  attempt('throw', () => on(e, 'n').throw(5));
  const it5 = on(e, 'n');
  log(it5.throw(new Error('t')));
  await tryAsync('t', () => it5.next());
  const paused = new EventEmitter();
  paused.pause = () => log('pause');
  paused.resume = () => log('resume');
  const it6 = on(paused, 'n', { highWaterMark: 2, lowWaterMark: 1 });
  for (let i = 0; i < 4; i++)
    paused.emit('n', i);
  for (let i = 0; i < 4; i++)
    log((await it6.next()).value);
  attempt('hwm', () => on(paused, 'n', { highWaterMark: 0 }));
  log(await it6.return(), await it6.next(), it6[Symbol.asyncIterator]() === it6, Object.keys(it6).join());
  // abort listener
  const ac3 = new AbortController();
  const d = addAbortListener(ac3.signal, () => log('never'));
  d[Symbol.dispose]();
  const d2 = addAbortListener(ac3.signal, () => log('aborted listener'));
  ac3.abort();
  addAbortListener(ac3.signal, (...x) => log('soon', x));
  log(Object.getPrototypeOf(d2));
  await 0;
  attempt('aal', () => addAbortListener(undefined, () => { }));
  attempt('aal', () => addAbortListener({}, () => { }));
  attempt('aal', () => addAbortListener(ac3.signal, 1));
  const m = new EventEmitter();
  const sy = Symbol('sy');
  for (let i = 0; i < 5; i++)
    m.setMaxListeners(4).on(sy, () => { });
  log(m.listenerCount(sy), m);
}
