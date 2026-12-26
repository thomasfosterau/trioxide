// Methods that strings have, some of which arrays have too, on values of unknown type.

const out: unknown[] = [];

const any = (text: string): any => JSON.parse(text);

function attempt(run: () => unknown): void {
  try {
    out.push(run());
  } catch (error) {
    out.push(`${(error as Error).name}: ${(error as Error).message}`);
  }
}

function each(value: any, first: any, second: any): void {
  attempt(() => value.charAt(first));
  attempt(() => value.charCodeAt(first));
  attempt(() => value.codePointAt(first));
  attempt(() => value.startsWith(first));
  attempt(() => value.endsWith(first));
  attempt(() => value.includes(first));
  attempt(() => value.indexOf(first));
  attempt(() => value.indexOf(first, second));
  attempt(() => value.slice());
  attempt(() => value.slice(first));
  attempt(() => value.slice(first, second));
  attempt(() => value.substring(first));
  attempt(() => value.substring(first, second));
  attempt(() => value.trim());
  attempt(() => value.trimStart());
  attempt(() => value.trimEnd());
  attempt(() => value.toLowerCase());
  attempt(() => value.toUpperCase());
}

class Listed extends Array<number> {
  includes(): boolean {
    return "own" as any;
  }
}

/** The method is looked up before its arguments run. */
function order(): void {
  const log: string[] = [];
  const note = (it: any): any => {
    log.push(String(it));
    return it;
  };
  attempt(() => any("null").charAt(note(1)));
  attempt(() => any("12").charAt(note(2)));
  const value = {
    get slice() {
      log.push("get");
      return (from: number) => `sliced from ${from}`;
    },
  } as any;
  attempt(() => value.slice(note(3)));
  attempt(() => any('"text"').slice(note({ valueOf: () => (log.push("valueOf"), 2) })));
  out.push(log.join());
}

function lists(): void {
  const list = any('[1, "a", null, 2, 1]');
  out.push(list.indexOf(1), list.indexOf(1, 1), list.indexOf("b"), list.includes(null));
  out.push(list.includes(undefined), list.slice(1, -1), list.slice(-2), list.slice());
  list.push(NaN, -0);
  out.push(list.includes(NaN), list.indexOf(NaN), list.includes(0), list.indexOf(0));
  const holes: any = [1, , 3];
  out.push(holes.includes(undefined), holes.indexOf(undefined), holes.indexOf(3));
  out.push(1 in holes.slice(), holes.slice(1).length);
  const sparse: any = [];
  sparse[5000000] = "far";
  out.push(sparse.indexOf("far"), sparse.includes("far"), sparse.slice(4999999).length);
  const listed: any = Listed.from([1, 2]);
  out.push(listed.includes(1), listed.indexOf(2), listed.slice(1) instanceof Listed);
  const own: any = [1];
  own.indexOf = () => "own";
  out.push(own.indexOf(1), own.slice(), new Set(own.slice()).size);
  const copy = list.slice();
  copy[0] = "changed";
  out.push(list[0], copy[0]);
}

export function main() {
  const texts = ['"Some Text"', '"  spaced\\t"', '"\\ud83d\\ude00 wide \\u0130"', '""'];
  for (const text of texts) {
    each(any(text), any("1"), any("3"));
    each(any(text), any("-2.5"), any("1e9"));
    each(any(text), any('"e"'), any("2"));
    each(any(text), any('"1"'), any('"2"'));
    each(any(text), undefined, null);
  }
  each(any('"has /x/"'), /x/, 1);
  each(any("[1, 2, 3]"), any("2"), any("3"));
  each(any('{ "charAt": 1 }'), 0, 1);
  each(any("5"), 0, 1);
  each(new String("boxed") as any, any("1"), any("3"));
  each(any('"text"'), Symbol("s"), 1);
  each(any('"text"'), 1n, 1);
  order();
  lists();
  const shown = out.map((it) => (typeof it === "object" || typeof it === "string" ? JSON.stringify(it) : String(it)));
  return shown.join("\n");
}
