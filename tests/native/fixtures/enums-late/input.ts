// Enums below code that runs first. Their members are constants, unless that code can read them
// before the enum exists.
const seen: string[] = [];
const started = Date.now();

function attempt(read: () => unknown): void {
  try {
    seen.push(String(read()));
  } catch (error) {
    seen.push((error as Error).name);
  }
}

attempt(readsEarly);
attempt(() => new Reader().read());

enum Op {
  Push,
  Add = 5,
  Print = "print",
}

enum Early {
  A = 1,
  B = 2,
}

const enum Flag {
  On = 1 << 3,
}

enum Calculated {
  A = 1,
  B = started > 0 ? 20 : 30,
  C = 7,
}

function readsEarly(): number {
  return Early.B;
}

class Reader {
  read(): number {
    return Early.A;
  }
}

function run(code: readonly Op[]): string {
  let total = 0;
  for (const op of code) {
    switch (op) {
      case Op.Push:
        total += 1;
        break;
      case Op.Add:
        total += Op.Add;
        break;
      case Op.Print:
        return `${op} ${total}`;
    }
  }
  return "end";
}

export function main(): void {
  console.log(run([Op.Push, Op.Add, Op.Push, Op.Print]), Op[0], Op[5], Flag.On);
  attempt(readsEarly);
  attempt(() => new Reader().read());
  console.log(seen.join(" "), Calculated.B, Calculated.C, started > 0);
}
