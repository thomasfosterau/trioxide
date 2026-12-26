// Reads through variables that functions share, while what runs changes the variables.

let shared: any = { name: "first", other: 1 };
let counter: any = 0;

const change = (value: any): any => {
  shared = value;
  return value;
};

function properties(): void {
  const own: any = { get name() { shared = null; return "getter"; }, plain: 1 };
  shared = own;
  console.log(shared.name, shared);
  shared = Object.create(own);
  console.log(shared.name, shared);
  for (const value of ["text", 5, [1, 2], new Uint8Array(3), () => 1, new Proxy({ length: "p" }, {})] as any[]) {
    shared = value;
    console.log(shared.length, shared.missing);
  }
  shared = undefined;
  try {
    console.log(shared.name);
  } catch (error) {
    console.log((error as Error).message);
  }
}

function comparisons(): void {
  shared = 1;
  console.log(shared === change(2), shared, change(3) === shared, shared === (shared = 4), shared);
  const local: any = shared;
  console.log(shared === local, local === shared, shared === shared, shared !== local, NaN === shared);
  shared = NaN;
  console.log(shared === shared, shared !== shared);
  console.log(counter === counter++, counter === 1, counter++ === counter, ++counter === counter);
  shared = { valueOf: () => change(7) };
  console.log(shared === +shared, shared, shared === 7);
  let late: any;
  const read = (): boolean => late === shared;
  console.log(read(), (late = shared, read()));
}

function sizes(): void {
  const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
  const arrays: any[] = [new Uint8Array(buffer), new Uint16Array(buffer, 2), new Float64Array(2), new BigInt64Array(buffer, 0, 1), Buffer.from("text"), new DataView(buffer, 1), buffer];
  const all = () => arrays.map((array) => `${array.byteLength}/${array.length}`).join(" ");
  console.log(all());
  buffer.resize(12);
  console.log(all());
  buffer.resize(4);
  console.log(arrays.filter((array) => !(array instanceof DataView)).map((array) => array.byteLength).join(" "));
  const own: any = new Uint8Array(2);
  Object.defineProperty(own, "byteLength", { value: "own" });
  class Mine extends Uint8Array {
    get byteLength(): any { return "mine"; }
  }
  const read = (array: any): any => array.byteLength;
  console.log(read(new Uint8Array(3)), read(own), read(new Mine(2)), read(Object.create(Mine.prototype)));
  try {
    read(Object.create(Uint8Array.prototype));
  } catch (error) {
    console.log((error as Error).name);
  }
}

export function main(): void {
  properties();
  comparisons();
  sizes();
}
