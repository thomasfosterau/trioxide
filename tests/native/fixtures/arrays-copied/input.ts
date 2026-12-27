// Copies of lists and arrays: spreads, `map`, `filter` and `concat`, with holes, optional lists,
// and callbacks and iterators that change what is copied.

interface Item {
  id: number;
  name: string;
}

const item = (id: number): Item => ({ id, name: `item ${id}` });

function typed(): void {
  const items = [item(1), item(2), item(3)];
  const none: Item[] = [];
  const maybe = (some: boolean): Item[] | undefined => (some ? items : undefined);
  const added = [...items, item(4)];
  const between = [item(0), ...items, item(9), ...none, ...(maybe(true) ?? []), item(10)];
  const absent = [...(maybe(false) ?? []), item(5)];
  console.log(added.map((it) => it.id), between.map((it) => it.id), absent.length);
  added.push(item(6));
  added.unshift(item(7));
  console.log(items.length, added.length, added[0].name, [...none].length);

  const many = Array.from({ length: 40 }, (_, index) => index * 1.5);
  console.log(many.filter((it) => it > 3).length, many.filter(() => false).length);
  console.log([...many, ...many, 1].length, many.map((it) => it * 2).at(-1));

  const sparse: number[] = [1, 2, 3];
  sparse[6] = 7;
  console.log(sparse.map((it) => it * 2), sparse.filter((it) => it > 1), [...sparse, 8]);
  const far: number[] = [1];
  far[5000] = 2;
  console.log(far.map((it) => it + 1).length, far.filter(() => true), [...far].length);

  const growing = [1, 2, 3];
  console.log(growing.map((it) => (growing.push(it), it * 2)), growing);
  const shrinking = [1, 2, 3, 4];
  console.log(shrinking.map((it) => (shrinking.pop(), it)), shrinking);
  const emptied = [1, 2, 3, 4];
  console.log(emptied.filter((it) => ((emptied.length = 1), it > 0)), emptied);
}

function untyped(): void {
  const data: any = JSON.parse('{"list":[1,"two",{"three":3},null],"empty":[]}');
  const { list, empty } = data;
  console.log([...list, 5], [0, ...list, 5, ...empty, ...list], [...empty], [, ...list, ,]);
  console.log(Math.max(...list.slice(0, 1), 7), Math.max(0, ...empty, ...[3, 9], 4));
  console.log(list.filter((it: any) => it), list.concat(empty, 6, list, [[7]]));

  const holes: any = [1, , 3];
  console.log([...holes, 4], holes.concat(holes), [].concat(holes, 5 as any), 1 in holes.concat());
  const self: any = [1, 2];
  self.push(...self, ...self);
  console.log(self, self.concat(self).length);

  const spreadable: any = { length: 2, 0: "a", [Symbol.isConcatSpreadable]: true };
  const whole: any = Object.assign([1, 2], { [Symbol.isConcatSpreadable]: false });
  console.log(list.concat(spreadable).length, [0].concat(whole).length);

  // A species that gives the array itself.
  const own: any = [1, 2, 3];
  own.constructor = { [Symbol.species]: function () { return own; } };
  console.log(own.concat([9, 8]) === own, Array.from(own));

  // An iterator that adds to the array while it is spread.
  const watched: any = [1, 2];
  watched[Symbol.iterator] = function* () {
    yield* [10, 20];
    watched.push(3);
    yield watched.length;
  };
  console.log([...watched, "end"], Math.max(...watched, 1), watched.length);

  // Elements that getters or the prototype have.
  const got: any = [1, 2, 3];
  Object.defineProperty(got, 1, { get: () => got.length * 100, enumerable: true });
  console.log([...got, 4].join(), got.concat(got).join(), got.filter((it: any) => it > 2).join());

  for (const wrong of [undefined, null, 1, {}] as any[]) {
    for (const spread of [() => [1, ...wrong, 2], () => Math.max(1, ...wrong, 2)]) {
      try {
        console.log(spread());
      } catch (error: any) {
        console.log(error.name);
      }
    }
  }
}

export function main(): void {
  typed();
  untyped();
}
