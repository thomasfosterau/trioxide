// The same calls of methods that strings and arrays have, where the program changes those.

const out: unknown[] = [];

const any = (text: string): any => JSON.parse(text);

function calls(): void {
  const text = any('"Some text"');
  const list = any("[1, 2, 3]");
  const all = [
    () => text.charAt(1),
    () => text.indexOf("e"),
    () => text.slice(1, 3),
    () => text.trim(),
    () => list.includes(2),
    () => list.indexOf(3),
    () => list.slice(1),
  ];
  out.push(
    all.map((run) => {
      try {
        return run();
      } catch (error) {
        return (error as Error).message;
      }
    }),
  );
}

export function main() {
  const text = String.prototype as any;
  const list = Array.prototype as any;
  calls();
  const { charAt, trim } = text;
  const { includes, slice } = list;
  text.charAt = function (at: number) {
    return `patched ${charAt.call(this, at)}`;
  };
  calls();
  text.charAt = charAt;
  calls();
  delete text.trim;
  calls();
  Object.defineProperty(text, "trim", { value: trim, configurable: true, writable: true });
  list.includes = () => "patched";
  calls();
  list.includes = includes;
  list.slice = undefined;
  calls();
  list.slice = slice;
  (Object.prototype as any)[1] = "inherited";
  const holes: any = [0, , 2];
  out.push(holes.indexOf("inherited"), holes.includes("inherited"), holes.slice());
  delete (Object.prototype as any)[1];
  calls();
  return out;
}
