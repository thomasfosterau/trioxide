// Generators, async functions, async iteration and top-level `await`.

function* count(limit: number) {
  for (let index = 0; index < limit; index++) {
    const skip: number | undefined = yield index;
    index += skip ?? 0;
  }
  return 'done';
}

async function* delayed(values: Iterable<number>) {
  for (const value of values) yield await Promise.resolve(value * 2);
}

const collect = async () => {
  const all = [];
  for await (const value of delayed(count(3))) all.push(value);
  return all;
};

console.log(await collect());
