// `push` and `call` have short ways, which only the language's own functions may take.

const message = (run: () => unknown): string => {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};

function pushes(target: any, value: any): any {
  return target.push(value);
}

function calls(target: any, ...rest: any[]): any {
  return target.call(rest[0], rest[1]);
}

function pushing(): void {
  const array: any[] = [1];
  console.log(pushes(array, 2), pushes(array, array), array.length, array[2] === array);
  const own: any = [1];
  own.push = (value: any) => `own ${value}`;
  console.log(pushes(own, 2), own.length);
  class Stack extends Array {
    push(value: any): any {
      super.push(value, value);
      return "stack";
    }
  }
  class Plain extends Array {}
  const stack = new Stack();
  console.log(pushes(stack, 1), stack.length, pushes(new Plain(), 1));
  console.log(pushes({ push: (it: any) => it + 1 }, 1));
  const like = { length: 1, push: Array.prototype.push };
  console.log(pushes(like, "a"), JSON.stringify(like));
  console.log(message(() => pushes(Object.freeze([1]), 2)));
  console.log(message(() => pushes(Object.preventExtensions([1]), 2)));
  console.log(message(() => pushes(Object.defineProperty([1], "length", { writable: false }), 2)));
  console.log(message(() => pushes(null, 2)));
  console.log(message(() => pushes({}, 2)).endsWith(".push is not a function"));
  const holes: any[] = [];
  holes[3] = 1;
  console.log(pushes(holes, 2), 0 in holes, holes.length);
  const list: any = [];
  const proxy = new Proxy(list, {
    set(target, key, value) {
      console.log("set", String(key));
      target[key] = value;
      return true;
    },
  });
  console.log(pushes(proxy, 1));
}

function pushingLate(): void {
  // The function is read before the argument is worked out.
  const array: any = [];
  const change = (): number => {
    array.push = () => "changed";
    return 1;
  };
  console.log(array.push(change()), array.push(2), array.length);
  const other: any = [];
  const push = Array.prototype.push;
  const patch = (): number => {
    Array.prototype.push = function (this: any[], ...values: any[]) {
      return -push.apply(this, values);
    };
    return 1;
  };
  console.log(other.push(patch()), other.push(2), pushes(other, 3), other.length);
  const frozen: any = [];
  const freeze = (): number => {
    Object.freeze(frozen);
    return 1;
  };
  Array.prototype.push = push;
  console.log(message(() => frozen.push(freeze())), frozen.length);
  Object.defineProperty(Array.prototype, "push", {
    configurable: true,
    get() {
      return (value: any) => `got ${value} for ${this.length}`;
    },
  });
  console.log(pushes([1], 2));
  Object.defineProperty(Array.prototype, "push", { configurable: true, writable: true, value: push });
  console.log(pushes([1], 2));
}

function calling(): void {
  const named = function (this: any, value: any) {
    return [this?.name, value, arguments.length].join();
  };
  console.log(calls(named, { name: "a" }, 1), (named as any).call(), named.call({ name: "b" }, 2));
  console.log(calls({ call: (a: any, b: any) => `own ${a} ${b}` }, 1, 2));
  console.log(message(() => calls({}, 1)), message(() => calls(undefined, 1)));
  console.log(message(() => (Object.create(named) as any).call({ name: "c" })));
  class Closed {}
  console.log(message(() => (Closed as any).call({})));
  console.log(calls(named.bind({ name: "bound" }), { name: "d" }, 3));
  console.log(Object.prototype.hasOwnProperty.call({ a: 1 }, "a"), [].slice.call("abc" as any).join());
  const call = Function.prototype.call;
  Function.prototype.call = function () {
    return "patched";
  } as any;
  console.log(calls(named, { name: "e" }, 1));
  Function.prototype.call = call;
  console.log(calls(named, { name: "f" }, 1));
}

function adding(): void {
  // A key that is there already but can't be written, and one that is new.
  const object: any = Object.defineProperty({}, "fixed", { value: 1 });
  for (const key of ["fixed", "new", "0", "new"]) {
    console.log(key, message(() => (object[key] = `${object[key]}+`)), JSON.stringify(object));
  }
  const base: any = {};
  const child = Object.create(base);
  const read = (): any => child.late;
  console.log(read(), read());
  base[["la", "te"].join("")] = 1;
  console.log(read());
}

export function main(): void {
  pushing();
  pushingLate();
  calling();
  adding();
}
