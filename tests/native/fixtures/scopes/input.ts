// What names mean in parameters, loops and classes, and other code that Test262 found was
// translated to Rust that didn't compile.

const x = "outer";

function fromVar(h = () => x) {
  var x = "inner";
  return h() + " " + x;
}
function fromLet(a = x) {
  let x = "inner";
  return a + " " + x;
}
function fromFunction(a: unknown = typeof late, b = { late: 1 }) {
  function late() {}
  return [a, typeof late, b.late];
}
const fromArrow = ({ a = x } = {}) => {
  const x = "inner";
  return a + " " + x;
};
declare const late: unknown;

function countArguments(first = arguments.length, second = arguments[2]) {
  return [first, second, arguments.length];
}
class Counts {
  method(first: unknown = arguments[1]) {
    return first;
  }
  static *generate(all = arguments) {
    yield all.length;
  }
  static given: unknown;
  static {
    (function (this: unknown, { all = arguments } = {}) {
      Counts.given = [all.length, arguments.length];
    })();
  }
}

let target: unknown = null;
class Targets {
  static field = new.target;
  static {
    target = new.target;
  }
}

function attempt(run: () => void) {
  try {
    run();
    return "done";
  } catch (error) {
    return (error as Error).name;
  }
}

export function main(): void {
  console.log(fromVar(), fromLet(), fromLet("given"), fromFunction(), fromArrow());
  console.log(countArguments(), (countArguments as any)(undefined, undefined, "third"));
  console.log((new Counts() as any).method(undefined, 5), Counts.generate().next(), Counts.given);
  console.log(target, Targets.field);

  console.log(
    // @ts-expect-error a constant
    attempt(() => { for (const i = 0; i < 1; i++) {} }),
    // @ts-expect-error a constant
    attempt(() => { for (const i of [1, 2]) i++; }),
    // @ts-expect-error a constant
    attempt(() => { const total = 0.5; total += 1; }),
  );
  console.log(Number.isFinite(1.5), Number.isNaN(0.5), isFinite(10), isNaN(3));

  // The function sees the loop's variable, not the one around the loop.
  let same: () => unknown = () => null;
  const loop = "around";
  for (let loop: unknown = (same = () => loop); ; ) break;
  console.log(same() === same, loop);

  if ((console ? "a" : "b") !== "a") console.log("not a");

  // Marks can't start a name in Rust.
  const _\u08d4 = 1, \u088e = 2;
  console.log(_\u08d4, \u088e);
}
