// Only the `arguments` of functions says that this file is sloppy code.

function counts() {
  return counts.arguments ? counts.arguments.length : -1;
}
console.log(counts(1, 2), counts(), counts.arguments);

const outer = function (a) {
  return inner(a);
};
function inner(b) {
  return [outer.arguments.length, inner.arguments.length, b];
}
console.log(outer(1, 2, 3));

// Other objects have such properties too.
const node = { type: 'CallExpression', arguments: ['a'] };
console.log(node.arguments.length);
