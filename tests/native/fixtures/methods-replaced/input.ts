// One call of a method whose prototypes, and what they hold, change between and during calls.

function Shape(this: any, size: number) {
  this.size = size;
}
Shape.prototype.area = function (this: any) {
  return this.size * this.size;
};

const make = (size: number): any => new (Shape as any)(size);

function call(it: any): unknown {
  try {
    return it.area();
  } catch (error) {
    return (error as Error).name;
  }
}

function again(it: any) {
  return [call(it), call(it), call(it)];
}

function replaced() {
  const it = make(3);
  const original = Shape.prototype.area;
  console.log(again(it));
  Shape.prototype.area = () => 'other';
  console.log(again(it));
  Shape.prototype.area = 5;
  console.log(again(it));
  delete Shape.prototype.area;
  console.log(again(it));
  Object.defineProperty(Shape.prototype, 'area', { get: () => () => 'from a getter', configurable: true });
  console.log(again(it));
  Object.defineProperty(Shape.prototype, 'area', { value: original, writable: true, configurable: true });
  console.log(again(it));
}

function shadowed() {
  const it = make(4);
  console.log(again(it));
  it.area = () => 'own';
  console.log(again(it));
  delete it.area;
  console.log(again(it));
  Object.setPrototypeOf(it, { area: () => 'another prototype' });
  console.log(again(it));
  Object.setPrototypeOf(it, null);
  console.log(again(it));
  const deep = Object.create(Object.create(make(5)));
  console.log(again(deep));
  Object.getPrototypeOf(deep).area = () => 'nearer';
  console.log(again(deep));
}

function during() {
  // Only the call still refers to the function that it replaces.
  const it = make(6);
  const original = Shape.prototype.area;
  Shape.prototype.area = (() => {
    const kept = { text: 'kept' };
    return function (this: any) {
      Shape.prototype.area = () => 'next';
      const waste = Array.from({ length: 100 }, (_, i) => ({ i }));
      return kept.text + waste.length + this.size;
    };
  })();
  console.log(again(it));
  Shape.prototype.area = original;
}

function kinds() {
  const values: any[] = [
    make(1),
    { area: () => 'literal' },
    new (class { area() { return 'class'; } })(),
    new Proxy(make(7), {}),
    Object.assign(() => 0, { area: () => 'function' }),
    Object.assign([1], { area: () => 'array' }),
    { area: class {} },
    'text', 5, null, undefined,
  ];
  for (let turn = 0; turn < 2; turn++) console.log(values.map(call));
  (Number.prototype as any).area = function () { return 'number ' + (this + 1); };
  console.log(values.map(call));
  delete (Number.prototype as any).area;
  console.log(values.map(call));
}

function chains() {
  const read = (it: any) => {
    try {
      return it.a.b.c;
    } catch (error) {
      return (error as Error).name;
    }
  };
  const inherits = Object.create({ b: { c: 'inherited' } });
  const getter = { get b() { return { c: 'getter' }; } };
  const values = [{ b: { c: 1 } }, inherits, getter, { b: null }, { b: 'text' }, {}, undefined];
  for (let turn = 0; turn < 3; turn++) console.log(values.map((a) => read({ a })));
}

function assigned() {
  const node: any = { next: null, value: 0 };
  const set = (next: any) => { node.next = next; };
  for (const next of [1, 'text', { value: 1 }, node, null, [node]]) {
    set(next);
    console.log(node.next === next);
  }
  Object.freeze(node);
  try {
    set(5);
  } catch (error) {
    console.log((error as Error).name, node.next.length);
  }
}

export function main() {
  replaced();
  shadowed();
  during();
  kinds();
  chains();
  assigned();
}
