// Programs can change what the objects of generators inherit, which loops notice.
function* count(n: number) {
  for (let i = 0; i < n; i++) yield i;
}

export function main() {
  const shared = Object.getPrototypeOf(Object.getPrototypeOf(count(0)));
  const { next } = shared;
  let calls = 0;
  shared.next = function (...values: unknown[]) {
    calls++;
    return next.apply(this, values);
  };
  let sum = 0;
  for (const x of count(4)) sum += x;
  console.log(sum, calls, [...count(2)], calls);
  shared.next = next;
  count.prototype[Symbol.iterator] = () => ["changed"][Symbol.iterator]();
  for (const x of count(4) as Iterable<unknown>) console.log(x);
}
