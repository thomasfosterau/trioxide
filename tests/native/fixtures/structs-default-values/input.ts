interface Options { width?: number; label?: string; wrap?: boolean; from?: number; deep?: { on?: boolean } }
function format({ width = 4, label = "none", wrap = true, from = Math.floor(2.5), deep: { on = false } = {} }: Options = {}): string {
  return `${label}:${width}:${wrap}:${from}:${on}`;
}
function pick([a = 1, b = a + 1]: (number | undefined)[] = []): number { return a * 10 + b; }
let calls = 0;
const next = (): number => ++calls;
function lazy({ n = next() }: { n?: number }): number { return n; }
export function main(): void {
  console.log(format(), format({ width: 0, label: "", wrap: false }), format({ from: 1.5, deep: {} }), format({ width: undefined, label: undefined, deep: { on: true } }));
  console.log(pick(), pick([5]), pick([undefined, 7]), pick([NaN, -0]));
  console.log(lazy({ n: 9 }), lazy({}), lazy({ n: undefined }), calls);
  let total = 0;
  for (let i = 0; i < 10; i++) { const { width = i, wrap = i % 2 === 0 }: Options = i % 3 ? { width: i * 2 } : { wrap: true }; total += wrap ? width : -width; }
  console.log(total);
}
