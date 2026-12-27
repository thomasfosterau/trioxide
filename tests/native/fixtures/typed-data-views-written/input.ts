// A writer and a reader of binary data, with their buffers in fields.
class Writer {
  private bytes = new Uint8Array(4);
  private view = new DataView(this.bytes.buffer);
  private at = 0;

  private grow(count: number): void {
    if (this.at + count <= this.bytes.length) return;
    const next = new Uint8Array(Math.max(this.bytes.length * 2, this.at + count));
    next.set(this.bytes);
    this.bytes = next;
    this.view = new DataView(next.buffer);
  }
  u8(value: number): this {
    this.grow(1);
    this.view.setUint8(this.at++, value);
    return this;
  }
  i16(value: number, isLittle = false): this {
    this.grow(2);
    this.view.setInt16(this.at, value, isLittle);
    this.at += 2;
    return this;
  }
  u32(value: number): this {
    this.grow(4);
    this.view.setUint32(this.at, value, true);
    this.at += 4;
    return this;
  }
  f32(value: number): this {
    this.grow(4);
    this.view.setFloat32(this.at, value);
    this.at += 4;
    return this;
  }
  f64(value: number): this {
    this.grow(8);
    this.view.setFloat64(this.at, value, true);
    this.at += 8;
    return this;
  }
  text(value: string): this {
    this.u8(value.length);
    for (let i = 0; i < value.length; i++) this.i16(value.charCodeAt(i), i % 2 === 0);
    return this;
  }
  done(): Uint8Array {
    return this.bytes.slice(0, this.at);
  }
}

class Reader {
  private at = 0;
  constructor(private bytes: Uint8Array) {}
  u8(): number {
    return this.bytes[this.at++]!;
  }
  text(): string {
    let out = "";
    for (let left = this.u8(); left > 0; left--) out += String.fromCharCode(this.u8() * 256 + this.u8());
    return out;
  }
  letter(): string {
    return String.fromCharCode(this.bytes[this.at++]);
  }
}

const attempt = (run: () => unknown): string => {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
};

export function main(): void {
  const out = new Writer().u8(300).u8(-1).i16(-2).i16(70000, true).u32(2 ** 32 + 5).u32(-1).u32(3.9).f32(0.1).f64(0.1).f64(NaN);
  console.log(out.text("hé→").u8(NaN).u8(Infinity).done().join(" "));
  console.log(new Reader(new Uint8Array([3, 0, 104, 0, 105, 33, 146])).text());
  const reader = new Reader(new Uint8Array([65, 66]));
  // Behind the end, there is `undefined`.
  console.log(JSON.stringify([reader.letter(), reader.letter(), reader.letter()]));
  const loose: any = "67.9";
  console.log(String.fromCharCode(loose), JSON.stringify(String.fromCharCode(undefined as any)), attempt(() => String.fromCharCode(1n as any)));

  const view = new DataView(new ArrayBuffer(8), 2, 4);
  console.log(view.setInt8(0, 1) === undefined, view.setInt32(0, 0x01020304), view.getInt32(0, true));
  const index = (value: number): number => value;
  console.log(attempt(() => view.setInt32(index(1), 5)), attempt(() => view.setUint8(index(-1), 5)));
  console.log(attempt(() => view.setUint8(index(1.7), 7)), view.getUint8(1), view.getUint32(0).toString(16));
  view.setUint16(NaN, 513, true);
  console.log(new Uint8Array(view.buffer).join());

  (view as any).setInt8 = (...all: unknown[]) => console.log("own", all.length, all);
  view.setInt8(1, 2);
  view.setInt8(1, 2, true);
}
