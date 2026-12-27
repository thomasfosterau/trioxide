// Reads of what the program's types say is a `DataView`: parameters, fields and lists.

class Reader {
  #at = 0;
  constructor(
    private readonly view: DataView,
    public other: DataView | null = null,
  ) {}
  byte(): number {
    return this.view.getUint8(this.#at++);
  }
  word(): number {
    const word = this.view.getUint32(this.#at, true);
    this.#at += 4;
    return word;
  }
  float(): number {
    const float = this.view.getFloat64(this.#at);
    this.#at += 8;
    return float;
  }
  sum(): number {
    let sum = 0;
    for (let i = 0; i < this.view.byteLength; i += 1) sum = (sum * 31 + this.view.getUint8(i)) | 0;
    return sum;
  }
  first(): number {
    return this.other!.getInt16(0) + 1;
  }
}

/** A view whose own method wins. */
class Loud extends DataView {
  override getUint8(at: number): number {
    return super.getUint8(at) + 1000;
  }
}

function sum(view: DataView, count: number): number {
  let sum = 0;
  for (let i = 0; i < count; i += 1) sum += view.getUint8(i) + view.getInt8(i);
  return sum;
}

function both(left: DataView, right: DataView, count: number): number {
  let same = 0;
  for (let i = 0; i < count; i += 1) if (left.getUint8(i) === right.getUint8(i)) same += 1;
  return same;
}

function all(view: DataView): string {
  return [view.getInt8(1), view.getUint8(1), view.getInt16(1), view.getUint16(1, true), view.getInt32(1), view.getUint32(1), view.getFloat32(1), view.getFloat64(1, true)].join();
}

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

const parse = (text: string): any => JSON.parse(text);

export function main() {
  const bytes = new Uint8Array(32).map((_, i) => (i * 37 + 200) & 255);
  const view = new DataView(bytes.buffer, 1);
  const reader = new Reader(view);
  console.log(reader.byte(), reader.word(), reader.float(), reader.byte(), reader.sum());
  console.log(all(view), sum(view, 31), both(view, new DataView(bytes.buffer), 31));

  attempt(() => reader.first());
  reader.other = new DataView(new Uint8Array([1, 2]).buffer);
  attempt(() => reader.first());
  attempt(() => sum(view, 32));
  attempt(() => view.getUint32(-1));
  attempt(() => reader.other!.getUint32(0));

  const loud = new Loud(bytes.buffer);
  console.log(new Reader(loud).sum(), both(view, loud, 3), loud.getUint8(0));
  const own = new DataView(bytes.buffer);
  own.getUint8 = () => 7;
  console.log(both(own, view, 31), new Reader(own).byte());

  attempt(() => sum(parse('null'), 1));
  attempt(() => sum(parse('null'), 0));
  try {
    sum(parse('{}'), 1);
  } catch (error) {
    console.log((error as Error).name);
  }

  const views = [view, new DataView(bytes.buffer, 4, 4)];
  let total = 0;
  for (const it of views) total += it.getUint16(2);
  console.log(total, views[1].getInt8(3));
  let maybe: DataView | undefined;
  console.log(maybe?.getInt8(0) ?? 'none');
  maybe = view;
  console.log(maybe?.getInt8(0) ?? 'none');

  const moved = new DataView(new ArrayBuffer(8));
  console.log(sum(moved, 8));
  structuredClone(moved.buffer, { transfer: [moved.buffer] });
  attempt(() => sum(moved, 8));
}
