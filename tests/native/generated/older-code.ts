// What compilers for older engines, and bundlers, make of functions.

export function scoped(all: Record<string, any>): () => unknown {
  var a = all.a;
  var b = all.b;
  var c = all.c;
  var d = all.d;
  let e = all.e;
  let f = all.f;
  let g = all.g;
  let h = all.h;
  function change() {
    a = b;
    c = d;
    e = f;
    g = h;
  }
  return function () {
    change();
    b = d = f = h = a;
    return [a, b, c, d, e, f, g, h];
  };
}

export function first(list: any): unknown {
  for (var i = 0; i < list.length; i++) {
    var item = list[i];
    if (item) return item;
  }
}

export function kind(name: any): number {
  switch (name) {
    case "a":
    case "b":
      return 1;
    case "c":
      return 2;
    case "d":
      return 3;
    default:
      return 0;
  }
}

export function forward(this: unknown, target: any): unknown {
  return arguments[1] || target.apply(this, arguments);
}
