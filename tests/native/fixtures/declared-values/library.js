// What the compiler knows nothing of: it only comes from texts.
const values = JSON.parse('{"name":"lamp","size":3,"isNew":true,"tags":["a","b"],"nested":{"code":"x)y"}}');

export const settings = values;

export function read(name) {
  return values[name];
}

export const later = async (name) => values[name];

export function rows(count) {
  return JSON.parse(JSON.stringify(Array.from({ length: count }, (_, id) => ({ id, name: `row ${id}`, note: id % 2 ? null : 'even' }))));
}

export class Store {
  constructor() {
    Object.assign(this, values);
  }
}

export function table(count, how) {
  const all = JSON.parse(JSON.stringify(Array.from({ length: count }, (_, id) => ({ id, name: `row ${id}`, tags: ['t'.repeat(id)] }))));
  if (how === 'frozen') return Object.freeze(all);
  return how === 'proxy' ? new Proxy(all, {}) : all;
}
