// Variables that a namespace exports are properties of it: uses inside and outside agree.
namespace Counter {
  export let count = 0;
  export var step = 1, unset: string | undefined;
  export let { width, size: [height = width * 2, ...others] = [] } = { width: 3, size: [undefined, 5, 6] as any[] };
  export const LIMIT = 3;
  export let onChange = function (this: unknown) {
    return this === undefined;
  };

  export function increment() {
    count += step;
    if (count > LIMIT) count = 0;
    return count++;
  }

  export function shadowed(count: number) {
    return { count, step };
  }

  export function assign() {
    ({ count, step = 7 } = { count: 40 } as { count: number; step?: number });
    [width, height] = [height, width];
    for (count of [1, 2]);
    return [count, step, width, height, typeof unset, onChange()];
  }

  export namespace Inner {
    export let depth = 1;
    export const outer = () => [depth++, count];
  }
}

// Another block sees what the first one exports, and only that.
namespace Counter {
  const local = increment() + LIMIT;
  export const total = () => local + count + Inner.depth;
  export let late = [step, others.length];
}

namespace A.B {
  export let c = 'nested';
  export const read = () => c;
}

export function main(): void {
  console.log(Counter.count, Counter.step, 'unset' in Counter, Counter.width, Counter.height, Counter.others);
  Counter.count = 2;
  console.log(Counter.increment(), Counter.count, Counter.increment(), Counter.count);
  console.log(Counter.shadowed(9), Counter.assign());
  Counter.count = 10;
  console.log(Counter.Inner.outer(), Counter.Inner.outer(), Counter.Inner.depth);
  console.log(Counter.total(), Counter.late);
  A.B.c = 'changed';
  console.log(A.B.read(), Object.keys(Counter).join());
}
