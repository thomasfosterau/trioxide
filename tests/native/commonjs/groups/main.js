// Groups in untyped code: callbacks that aren't functions, keys that are objects, and what only looks like a prototype.

let calls = 0;
const key = { toString() { calls++; return "k"; } };
const obj = Object.groupBy([1, 2], function () { return key; });
console.log(calls, obj.k);
try { Object.groupBy([], null); console.log('none'); } catch (e) { console.log(e.name); }
try { Map.groupBy([], {}); console.log('none'); } catch (e) { console.log(e.name); }
var __proto__ = 2;
var o = { __proto__, __proto__ };
console.log(Object.keys(o));
const make = (__proto__) => ({ __proto__, b: 1 });
console.log(Object.keys(make(5)), JSON.stringify(make([1])));
try { Object.groupBy(null, (x) => x); } catch (e) { console.log(e.name); }
console.log(Object.groupBy([1, 2, 3], (x) => x % 2 ? 'odd' : 'even'));
const by = (x) => ({ toString: () => 'n' + (x % 2) });
console.log(Object.groupBy([1, 2, 3], by), Map.groupBy([1, 2], by).size);
