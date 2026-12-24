// Lists of Numbers in every kind of expression, and what their elements are given to.

const log = (...values: unknown[]) => console.log(...values);

function attempt(run: () => void) {
  try {
    run();
  } catch (error) {
    log((error as Error).name, (error as Error).message);
  }
}

function order() {
  const numbers = [1, 2, 3];
  const grow = () => {
    numbers.push(9);
    numbers[0] = 50;
    return numbers.length;
  };
  numbers[0] += grow();
  let i = 0;
  numbers[i++] += numbers[i++] * 10;
  numbers[i] = i = 1;
  log(numbers[0], numbers[1], numbers[2], numbers[3], i);
  const old = numbers[i]++;
  const next = ++numbers[i];
  const below = numbers[7]--;
  log(old, next, below, numbers[7], numbers.length, (numbers[1] = 8), (numbers[1] -= 3));
  numbers[numbers.length] = numbers.length;
  log(numbers[numbers.length - 1]);
}

function matrices() {
  const size = 3;
  const rows: number[][] = [];
  for (let y = 0; y < size; y++) {
    const row: number[] = [];
    for (let x = 0; x < size; x++) row.push(y * size + x);
    rows.push(row);
  }
  let trace = 0;
  for (let i = 0; i < size; i++) trace += rows[i][i];
  rows[1][1] *= 2;
  for (const row of rows) {
    let total = 0;
    for (const cell of row) total += cell;
    log(total, row.length);
  }
  log(trace, rows[2][0], rows[0][9]);
  attempt(() => log(rows[5][0]));
  attempt(() => {
    rows[5][0] = 1;
  });
  attempt(() => {
    rows[5][0]++;
  });
}

function withDefault(value = 5, other?: number): string {
  return `${value} ${other}`;
}

class Meter {
  last: number | undefined = undefined;
  readings: number[] = [];
  read(index: number) {
    this.last = this.readings[index];
    return this.last;
  }
}

function given() {
  const numbers = [1, 2];
  log(withDefault(numbers[0], numbers[1]), withDefault(numbers[4], numbers[5]));
  const meter = new Meter();
  meter.readings.push(4);
  log(meter.read(0), meter.read(1), meter.last, typeof meter.last);
  const picked = numbers[0] > 0 ? numbers[1] : null;
  const nothing = numbers[3] ? 1 : numbers[3];
  log(picked, nothing, (numbers[0], numbers[1]), void numbers[0]);
  const text = numbers[1] + "a" + numbers[8];
  log(text, `${numbers[0]}`, [numbers[0], numbers[6]], { value: numbers[6] });
  let missing;
  missing = numbers[9];
  log(missing, missing === null, missing == undefined, numbers[0] == (true as unknown));
  switch (numbers[5]) {
    case 1:
      log("one");
      break;
    case undefined:
      log("undefined");
  }
  switch (numbers[0]) {
    case 1:
      log("one");
  }
  const table: Record<string, string> = { undefined: "none", 2: "two" };
  log(table[numbers[1]], table[numbers[9]]);
}

function loops() {
  const numbers = [3, 0, 4];
  let popped;
  while ((popped = numbers.pop())) log(popped);
  log(popped, numbers.length);
  do numbers.push(numbers.length * 2);
  while (numbers.length < 4);
  // One that grows while it is iterated.
  for (const number of numbers) {
    if (numbers.length < 8) numbers.push(number + 1);
    if (number === 4) continue;
    if (number > 6) break;
    log(number);
  }
  const adders: (() => number)[] = [];
  for (let number of numbers) {
    number += 1;
    adders.push(() => number++);
  }
  log(adders[0](), adders[0](), adders[1]());
  for (const number of numbers) {
    if (number) break;
    log(number || "zero");
  }
}

function assigned() {
  const numbers: (number | undefined)[] = [1, 2, 3];
  numbers[1] = undefined;
  numbers.push(undefined);
  log(numbers[1], numbers.length, numbers[3]);
  for (const number of numbers) log(number ?? "none", number! + 1);
  let current = numbers[0];
  for (let i = 0; i < 3; i++) current = numbers[i];
  log(current);
  let maybe: number | undefined;
  if (numbers.length > 2) maybe = numbers[2];
  log(maybe, maybe === 3);
}

function* each(numbers: number[]) {
  for (const number of numbers) yield number;
}

async function later(numbers: number[]) {
  for (const number of numbers) {
    await null;
    log("later", number);
  }
  return numbers[0];
}

// The strings and objects among these must not end up in a list of Numbers.
function conversions() {
  const numbers = [0, 0];
  numbers[0] += JSON.parse("2");
  numbers[1] = +"7";
  log(numbers[0], numbers[1]);
  const strings = [0];
  strings[0] += "x" as unknown as number;
  log(strings[0]);
  const parsed = [0];
  parsed[0] -= "4" as unknown as number;
  parsed.push(parsed[0] * ("3" as unknown as number));
  log(parsed[0], parsed[1]);
  attempt(() => {
    const large = [1];
    large[0] += 1n as unknown as number;
  });
  attempt(() => {
    const large = [1];
    large.push(large[0] * (2n as unknown as number));
  });
  const symbols = [1];
  attempt(() => {
    symbols[0] *= Symbol("s") as unknown as number;
  });
  log(symbols[0]);
}

export async function main(): Promise<void> {
  order();
  matrices();
  given();
  loops();
  assigned();
  log([...each([1, 2])].length);
  log(await later([5, 6]));
  conversions();
}
