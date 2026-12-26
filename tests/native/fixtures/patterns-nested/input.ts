type Any = any;

function attempt(run: () => void): void {
  try {
    run();
    console.log('fine');
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

export const {
  first: { value: exported },
  second,
} = { first: { value: 1 }, second: 2 };

export function main(): void {
  console.log(exported, second);
  const empty: Any = {};
  const holder: Any = { none: null, inner: {} };
  attempt(() => {
    const { a: { b } } = empty;
    console.log(b);
  });
  attempt(() => {
    const { a: { b }, c } = empty;
    console.log(b, c);
  });
  attempt(() => {
    const { a: { b }, c } = holder.missing;
    console.log(b, c);
  });
  attempt(() => {
    const { a: { b } } = holder.missing;
    console.log(b);
  });
  attempt(() => {
    const { none: { b } } = holder;
    console.log(b);
  });
  attempt(() => {
    const { inner: { deep: { b } }, c } = holder;
    console.log(b, c);
  });
  attempt(() => {
    (({ a: { b } }: Any) => console.log(b))(empty);
  });
  attempt(() => {
    (({ a: { b }, c }: Any) => console.log(b, c))(undefined);
  });
  attempt(() => {
    for (const { a: { b }, c } of [empty]) console.log(b, c);
  });

  // Everything is read in the order of the pattern.
  const order: string[] = [];
  const seen = (name: string, value: unknown) => ({
    get [name]() {
      order.push(name);
      return value;
    },
  });
  const watched: Any = Object.defineProperties(
    {},
    {
      ...Object.getOwnPropertyDescriptors(seen('a', seen('b', 1))),
      ...Object.getOwnPropertyDescriptors(seen('c', undefined)),
      ...Object.getOwnPropertyDescriptors(seen('d', seen('e', 2))),
    },
  );
  const { a: { b }, c = order.push('default'), d: { e } } = watched;
  console.log(b, c, e, order.join());
  const { a: { b: again }, ...rest } = watched;
  console.log(again, Object.keys(rest).join());

  var { x: { y: early }, z = early } = { x: { y: 5 } } as Any;
  console.log(early, z);
  for (let { from: { start }, to } = { from: { start: 0 }, to: 2 }; start < to; start++) {
    console.log(start, to);
  }
}
