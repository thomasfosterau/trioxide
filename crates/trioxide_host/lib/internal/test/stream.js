// What happens to the tests, as events and as a stream of them, which the reporters read.

import { Readable } from 'stream';

export class TestsStream extends Readable {
  #buffer = [];
  #canPush = true;

  constructor() {
    super({ objectMode: true, highWaterMark: Number.MAX_SAFE_INTEGER });
  }

  _read() {
    this.#canPush = true;
    while (this.#buffer.length > 0 && this.#send(this.#buffer.shift()));
  }

  #send(message) {
    if (this.#canPush) this.#canPush = this.push(message);
    else this.#buffer.push(message);
    return this.#canPush;
  }

  #tell(type, data) {
    this.emit(type, data);
    this.#send({ type, data });
  }

  #tellResult(type, [nesting, loc, testNumber, name, details, directive]) {
    this.#tell(type, { __proto__: null, name, nesting, testNumber, details, ...loc, ...directive });
  }

  fail(...result) {
    this.#tellResult('test:fail', result);
  }

  ok(...result) {
    this.#tellResult('test:pass', result);
  }

  complete(...result) {
    this.#tellResult('test:complete', result);
  }

  plan(nesting, loc, count) {
    this.#tell('test:plan', { __proto__: null, nesting, count, ...loc });
  }

  getSkip(reason) {
    return { __proto__: null, skip: reason ?? true };
  }

  getTodo(reason) {
    return { __proto__: null, todo: reason ?? true };
  }

  enqueue(nesting, loc, name, type) {
    this.#tell('test:enqueue', { __proto__: null, nesting, name, type, ...loc });
  }

  dequeue(nesting, loc, name, type) {
    this.#tell('test:dequeue', { __proto__: null, nesting, name, type, ...loc });
  }

  start(nesting, loc, name) {
    this.#tell('test:start', { __proto__: null, nesting, name, ...loc });
  }

  diagnostic(nesting, loc, message, level = 'info') {
    this.#tell('test:diagnostic', { __proto__: null, nesting, message, level, ...loc });
  }

  summary(nesting, file, success, counts, duration_ms) {
    this.#tell('test:summary', { __proto__: null, success, counts, duration_ms, file });
  }

  end() {
    this.#send(null);
  }
}
