// What `instanceof` asks a function, and which functions answer in their own way.

const is = (value: any, target: any): string => {
  try {
    return String(value instanceof target);
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};

class Base {}
class Child extends Base {}
class Even {
  static [Symbol.hasInstance](value: any): boolean {
    return value % 2 === 0;
  }
}
class More extends Even {}
function Old(this: any): void {}

export function main(): void {
  const all: any[] = [
    1, "text", null, undefined, {}, [], () => 1, new Map(), new Set(), new Date(0), /x/,
    new Base(), new Child(), new (Old as any)(), Object.create(null), Object.create(Child.prototype),
  ];
  const targets: any[] = [
    Object, Array, Function, Map, Set, Date, RegExp, Base, Child, Even, More, Old, Promise, Error,
  ];
  for (const target of targets) {
    console.log(target.name, all.map((value) => (is(value, target) === "true" ? 1 : 0)).join(""));
  }

  // From here on functions change after they were asked.
  Object.defineProperty(Child, Symbol.hasInstance, { configurable: true, value: () => "yes" });
  console.log(is(1, Child), is(new Child(), Base));
  delete (Child as any)[Symbol.hasInstance];
  console.log(is(1, Child), is(new Child(), Child));
  Object.defineProperty(Base, Symbol.hasInstance, {
    configurable: true,
    get() {
      console.log("read by", this.name);
      return undefined;
    },
  });
  console.log(is(new Child(), Child), is(new Child(), Base));
  delete (Base as any)[Symbol.hasInstance];
  console.log(is(new Child(), Child));

  const old = new (Old as any)();
  Old.prototype = {};
  console.log(is(old, Old), is(Object.create(Old.prototype), Old));
  Old.prototype = 1;
  console.log(is(old, Old), is(1, Old));
  Old.prototype = Object.prototype;
  console.log(is(old, Old));

  const arrow = (): number => 1;
  console.log(is({}, arrow), is(1, arrow), is({}, {}), is({}, undefined), is({}, Math.max));
  console.log(is({}, async function f() {}), is({}, function* g() {}));
  console.log(is(new Child(), Base.bind(null)), is({}, Base.bind(null)), is(3, Even.bind(null)));

  const alone: any = function () {};
  const made = new alone();
  Object.setPrototypeOf(alone, null);
  console.log(is(made, alone), is({}, alone));
  Object.setPrototypeOf(alone, { [Symbol.hasInstance]: () => 1 });
  console.log(is({}, alone));
  Object.setPrototypeOf(alone, new Proxy(Function.prototype, {
    get(target, key, receiver) {
      console.log("get", String(key));
      return Reflect.get(target, key, receiver);
    },
  }));
  console.log(is(made, alone));

  const proxied: any = new Proxy(Base, {
    get(target, key, receiver) {
      console.log("get", String(key));
      return Reflect.get(target, key, receiver);
    },
  });
  console.log(is(new Base(), proxied), is(1, proxied));
  const hidden: any = new Proxy({}, {
    getPrototypeOf() {
      console.log("asked");
      return Base.prototype;
    },
  });
  console.log(is(hidden, Base), is(Object.create(hidden), Base), is(hidden, Map));

  let deep: any = new Base();
  for (let i = 0; i < 40; i++) deep = Object.create(deep);
  console.log(is(deep, Base), is(deep, Map));
  let far: any = Base;
  for (let i = 0; i < 40; i++) far = class extends far {};
  console.log(is(new far(), far), is(new far(), Base), is({}, far));
  console.log(is(1, 1));
  try {
    (Function.prototype as any)[Symbol.hasInstance] = () => true;
  } catch (error) {
    console.log((error as Error).name);
  }
}
