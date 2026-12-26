// `instanceof`, the names of arrays' elements and texts cut from texts: the shortcuts for what is
// usual have to leave what is unusual alone.

class Plain {}
class Child extends Plain {}
class Even {
  static [Symbol.hasInstance](value: unknown) {
    return typeof value === 'number' && value % 2 === 0;
  }
}
function Old(this: any) {}

function is(value: any, type: any): string {
  try {
    return String(value instanceof type);
  } catch (error) {
    return (error as Error).name;
  }
}

function names(value: any): string {
  return `${Object.keys(value).join()}|${Object.getOwnPropertyNames(value).join()}`;
}

export function main() {
  const log: unknown[] = [];
  const values: any[] = [new Plain(), new Child(), 2, 3, null, 'text', [], () => 1, new (Old as any)()];
  const bound: any = Plain.bind(null);
  const types: any[] = [Plain, Child, Even, Old, Object, Array, Function, bound, {}, null, () => 1];
  for (const type of types) log.push(values.map((value) => is(value, type)).join());

  const own: any = function () {};
  Object.defineProperty(own, Symbol.hasInstance, { value: () => 'yes' });
  log.push(is(1, own));
  const noMethod: any = function () {};
  Object.defineProperty(noMethod, Symbol.hasInstance, { value: undefined });
  log.push(is(new noMethod(), noMethod), is({}, noMethod));

  const holes = [1, , 3];
  const extra: any = [1, 2];
  extra.name = 'x';
  const frozen = Object.freeze([1, 2]);
  const hidden: any = [1, 2, 3];
  Object.defineProperty(hidden, 1, { enumerable: false });
  const sparse: any[] = [];
  sparse[5] = 1;
  const typed = new Uint8Array(3);
  for (const list of [[], [1, 2], holes, extra, frozen, hidden, sparse, typed, 'ab']) log.push(names(list));

  const text = 'a<b&c"d';
  let escaped = '';
  let last = 0;
  for (const pattern = /[<&"]/g; pattern.test(text); ) {
    const at = pattern.lastIndex - 1;
    escaped += text.substring(last, at) + `&#${text.charCodeAt(at)};`;
    last = at + 1;
  }
  log.push(escaped + text.substring(last), text.substring(0), text.slice(0, 99), '' + text + '', text.substring(3, 3));
  return log.map(String);
}
