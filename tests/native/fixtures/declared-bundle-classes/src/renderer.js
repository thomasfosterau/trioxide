/** @typedef {string | Renderer} Item */

export class State {
  #uid = 0;
  title = '';

  next() {
    return `s${++this.#uid}`;
  }
}

export class Renderer {
  /** @type {Item[]} */
  #out = [];
  /** @type {Renderer | undefined} */
  #parent;
  /** @type {State} */
  global;

  /**
   * @param {State} global
   * @param {Renderer | undefined} [parent]
   */
  constructor(global, parent) {
    this.global = global;
    this.#parent = parent;
  }

  /** @param {string} text */
  push(text) {
    this.#out.push(text);
  }

  /** @param {(renderer: Renderer) => void} fill */
  child(fill) {
    const child = new Renderer(this.global, this);
    this.#out.push(child);
    fill(child);
  }

  depth() {
    let depth = 0;
    let at = this.#parent;
    while (at) {
      depth += 1;
      at = at.#parent;
    }
    return depth;
  }

  /** @param {Renderer} other */
  static join(other) {
    let text = other.global.next();
    for (const item of other.#out) {
      text += typeof item === 'string' ? item : `(${Renderer.join(item)})`;
    }
    return text;
  }

  /** @param {Renderer | null} other */
  static size(other) {
    return other === null ? -1 : other.#out.length + other.#out.length;
  }
}
