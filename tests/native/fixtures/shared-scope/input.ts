// Functions that change many variables of the function around them, which share one binding.

function make(start: number) {
  let a = start;
  let b = "b";
  let c: number[] = [];
  let d = false;
  let e: string | undefined;
  let f: unknown = null;
  let g = 0;
  var h = 1;
  var i: unknown;
  const reset = () => {
    a = start;
    b = "b";
    c = [];
    d = !d;
    e = undefined;
    f = { a };
    g = 0;
    h = 1;
    i = late;
  };
  const step = (by: number) => {
    a += by;
    b += a;
    c.push(a);
    e = b + e;
    f = [f, a];
    g++;
    h *= 2;
    i = () => step;
  };
  const show = () => [a, b, c, d, e, f, g, h, typeof i];
  let message = "";
  try {
    reset();
  } catch (error) {
    message = (error as Error).message;
  }
  let late = 7;
  late++;
  const made: (() => number)[] = [];
  for (let round = 0; round < 3; round++) {
    let own = round;
    made.push(() => (own += g));
  }
  function* values() {
    let last = a;
    const change = () => (last += h);
    while (g < 5) {
      step(last);
      yield change();
    }
  }
  return { reset, step, show, made, values, message: () => message };
}

export function main(): void {
  const first = make(1);
  const second = make(10);
  first.step(2);
  first.step(3);
  second.step(1);
  console.log(first.message());
  console.log(first.show(), second.show());
  console.log(first.made.map((it) => it() + it()));
  console.log([...second.values()], second.show());
  first.reset();
  console.log(first.show());
}
