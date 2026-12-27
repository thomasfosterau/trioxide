async function named(a, b = 1) { await a; /* kept */ }
const arrow = (x) => x + 1;
class Shape { static size = 1; area() { return 2; } }

class Methods { static  make(a){return a} get  size(){return 1} static async *[Symbol.iterator]( ) { } }

// A pass changes this one, so the module is printed anew.
function twice(x) { return x * 2; }

export function texts() {
  return [
    named.toString(),
    String(arrow),
    Shape.toString(),
    (class {}).toString(),
    { async foo(a) { await a; } }.foo.toString(),
    Object.keys({ [arrow]: 1 })[0],
    Object.keys({ [() =>  1]() {} })[0],
    Object.getOwnPropertyNames(class { static [() =>  2]() {} })[3],
    Methods.make.toString(),
    Methods[Symbol.iterator].toString(),
    Object.getOwnPropertyDescriptor(Methods.prototype, "size").get.toString(),
    `${twice(4) + 1 + 2}`,
    new Shape().area.toString(),
  ];
}
