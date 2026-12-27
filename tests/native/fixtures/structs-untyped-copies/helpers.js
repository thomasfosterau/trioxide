// Helpers without types, which are used with values of several types.

export class Stack {
  constructor() {
    this.items = [];
  }
  push(item) {
    this.items.push(item);
    return this;
  }
  pop() {
    return this.items.pop();
  }
  get size() {
    return this.items.length;
  }
}

export function last(list) {
  return list[list.length - 1];
}

export const chunk = (list, size) => {
  const chunks = [];
  for (let at = 0; at < list.length; at += size) chunks.push(list.slice(at, at + size));
  return chunks;
};

/** Uses another helper. */
export function lasts(list, size) {
  return chunk(list, size).map((it) => last(it));
}

export function unique(list) {
  const seen = new Set();
  const found = [];
  for (const it of list) {
    if (seen.has(it)) continue;
    seen.add(it);
    found.push(it);
  }
  return found;
}

/** Is used as a value too. */
export function twice(value) {
  return [value, value];
}
