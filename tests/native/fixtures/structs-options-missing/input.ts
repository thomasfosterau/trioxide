// Options that no call gives, or only as `undefined`.
interface Options {
  width?: number;
  height?: number;
  name?: string;
  isWide?: boolean;
  onDone?: (area: number) => string;
  tags?: string[];
}

function area({ width = 1, height = 2 }: Options = {}): number {
  return width * height;
}

function label({ width = 1, name = 'none', isWide = width > 5 }: Options): string {
  return `${name} ${width} ${isWide}`;
}

function describe(it: Options): string {
  const { name, ...others } = it;
  return [
    typeof it.name,
    String(name),
    `${it.isWide}`,
    it.name?.length ?? 'no length',
    it.tags?.join() ?? 'no tags',
    it.onDone?.(2) ?? 'not called',
    'name' in it,
    'width' in it,
    Object.keys(others).join('+'),
    JSON.stringify(it),
  ].join(' ');
}

function sum(it: Options): number {
  return (it.width ?? NaN) + (it.height as number);
}

/** Given and changed later. */
function filled(it: Options): Options {
  const copy: Options = { ...it };
  copy.name ??= 'given';
  return copy;
}

function isSame(a: Options, b: Options): boolean {
  return a === b || a.name === b.name;
}

let last: Options | undefined;

export function main(): void {
  console.log(area(), area({}), area({ width: 3 }), area({ width: undefined }));
  console.log(label({}), label({ width: 6 }), label({ width: undefined }));
  console.log(describe({ width: 1 }));
  console.log(describe({ width: 1, name: undefined }));
  console.log(sum({ width: 1 }), sum({}));
  console.log(filled({ width: 2 }), filled({}).name);
  const one = { width: 1 };
  console.log(isSame(one, one), isSame({ width: 1 }, { width: 2 }));
  last = { width: 9 };
  console.log(last.height, last.name === undefined, last);
  const all: Options[] = [{ width: 1 }, { width: 2 }, {}];
  console.log(all.map((it) => it.height ?? it.width ?? 0).join(), all.filter((it) => it.name).length);
}
