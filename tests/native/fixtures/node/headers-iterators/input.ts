import { inspect } from 'node:util';
const NextOf = (value: object) => Object.getPrototypeOf(value) as { next: () => unknown };
export function main(): void {
  const headers = new Headers([['b', '2'], ['A', '1'], ['Set-Cookie', 'x=1'], ['set-cookie', 'y=2']]);
  console.log([...headers], [...headers.keys()], [...headers.values()], Array.from(headers.entries()));
  for (const [name, value] of headers) console.log(name, value);
  for (const pair of headers) console.log(pair);
  headers.forEach((value, name, all) => console.log(name, value, all === headers));
  const iterator = headers.entries();
  console.log(iterator.next(), inspect(iterator), Object.prototype.toString.call(iterator));
  headers.append('zz', 'late');
  headers.delete('b');
  console.log([...iterator], iterator.next());
  headers.append('zzz', 'later');
  console.log(iterator.next(), iterator.next());
  const prototype = NextOf(iterator);
  console.log(Object.getOwnPropertyDescriptors(prototype), Reflect.ownKeys(prototype));
  console.log(prototype.next.name, prototype.next.length, prototype === NextOf(headers.keys()));
  for (const wrong of [undefined, {}, [].values(), new Map().entries(), new FormData().entries(), prototype]) {
    try {
      console.log(prototype.next.call(wrong));
    } catch (error) {
      console.log((error as Error).name, (error as Error).message);
    }
  }
  console.log(headers.keys().map((name) => name.length).toArray(), new Map(headers), Object.fromEntries(headers));
  const form = new FormData();
  form.append('one', '1');
  form.append('two', '2');
  console.log([...form], [...form.keys()], form.entries().next());
  try { console.log(structuredClone(headers.keys())); } catch (error) { console.log((error as Error).message); }
  const { next } = prototype;
  let calls = 0;
  prototype.next = function () { calls++; return next.call(this); };
  for (const [name] of headers) console.log(name);
  prototype.next = next;
  console.log(calls);
}
