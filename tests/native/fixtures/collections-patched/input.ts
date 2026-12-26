// Making arrays and collections from arrays when the methods they use were replaced.
/* eslint-disable */
type Any = any;

const keep = (it: Any): Any => it;

export function main() {
  const { add } = Set.prototype;
  const { set } = Map.prototype;
  Set.prototype.add = function (it: Any) {
    return add.call(this, `${it}?`);
  };
  Map.prototype.set = function (key: Any, value: Any) {
    return set.call(this, value, key);
  };
  console.log([...new Set(keep([1, 2]))].join(), [...new Map(keep([[1, 2]])).keys()].join());
  Set.prototype.add = add;
  Map.prototype.set = set;
  console.log([...new Set(keep([1, 2]))].join(), [...new Map(keep([[1, 2]])).keys()].join());

  const array: Any = Array.prototype;
  const iterate = array[Symbol.iterator];
  array[Symbol.iterator] = function* () {
    for (let i = this.length; i-- > 0;) yield this[i];
  };
  console.log(Array.from(keep([1, 2, 3])).join(), [...new Set(keep([1, 2])) as Any].join());
  const made = (function (..._: Any[]) {
    return keep(arguments);
  })(1, 2);
  console.log(made[Symbol.iterator] === iterate, [...made].join());
  array[Symbol.iterator] = iterate;

  const { constructor } = array;
  array.constructor = { [Symbol.species]: function (length: Any) { return { length, made: true }; } };
  console.log(JSON.stringify([keep([1, 2]).map(String), keep([1, 2]).slice(1)]));
  array.constructor = constructor;
  console.log(JSON.stringify([keep([1, 2]).map(String), keep([1, 2]).slice(1)]));
}
