// @ts-nocheck
// Code that only runs sometimes, or that throws, which optimisations once took for code that
// always runs or for code without effects. Test262 found these.

function t(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error) {
    console.log(name, error.name, error.message);
  }
}

export function main() {
  t("chain fold", () => {
    const a = undefined;
    let x = 1;
    a?.[++x];
    return x;
  });
  t("chain call", () => {
    const o = {};
    let x = 1;
    o.f?.((x = 5));
    return x;
  });
  t("chain call2", () => {
    const o = { f() {} };
    let x = 1;
    o.f?.((x = 5));
    return x;
  });
  t("chain two", () => {
    const o = { a: undefined };
    let x = 1;
    o?.[((x = 2), "a")]?.[(x = 3)];
    return x;
  });
  t("chain delete", () => {
    let o;
    let x = 1;
    delete o?.[(x = 2)];
    return x;
  });
  t("chain paren", () => {
    let o;
    let x = 1;
    o?.a?.b((x = 2));
    return x;
  });
  t("logical", () => {
    let a = 1,
      x = 1;
    a ??= ++x;
    return x;
  });
  t("logical2", () => {
    let a = 0,
      x = 1;
    a &&= ++x;
    return x;
  });
  t("logical3", () => {
    let a = 0,
      x = 1;
    a ||= ++x;
    return x;
  });
  t("default", () => {
    let x = 1;
    const { a = ++x } = { a: 1 };
    return x;
  });
  t("default2", () => {
    let x = 1,
      a;
    [a = ++x] = [1];
    return x;
  });
  t("default3", () => {
    let x = 1;
    ((a = ++x) => a)(1);
    return x;
  });
  t("default4", () => {
    let x = 1;
    const { a = ++x } = {};
    return x;
  });
  t("default5", () => {
    const f = (a, b = (a = 5)) => [a, b].join();
    return [f(1), f(1, 2)].join();
  });
  t("switch", () => {
    let x = 1;
    switch (1) {
      case 1:
        break;
      case ++x:
    }
    return x;
  });
  t("switch2", () => {
    let x = 1;
    switch (3) {
      case 1:
        break;
      case ++x:
    }
    return x;
  });
  t("cond", () => {
    let x = 1;
    true ? 0 : ++x;
    return x;
  });
  t("nullish", () => {
    let x = 1;
    0 ?? ++x;
    return x;
  });
  t("chain in arg", () => {
    let o,
      x = 1;
    const f = (a) => a;
    f(o?.m((x = 2)));
    return x;
  });
  t("super twice", () => {
    let n = 0;
    class A {
      constructor() {
        n++;
      }
    }
    class B extends A {
      constructor() {
        const s = () => super();
        s();
        try {
          s();
        } catch (e) {
          n += 10;
        }
      }
    }
    new B();
    return n;
  });
  t("super args", () => {
    class A {
      constructor(v) {
        this.v = v;
      }
    }
    class B extends A {
      constructor() {
        (() => {
          super(7);
        })();
      }
    }
    return new B().v;
  });
  t("super field", () => {
    class A {}
    class B extends A {
      x = 1;
      constructor() {
        (() => super())();
      }
    }
    return new B().x;
  });
  t("super inline", () => {
    class A {
      a = 1;
    }
    class B extends A {
      b = 0;
      constructor() {
        ((_) => super())(0);
        this.b = 2;
      }
    }
    return JSON.stringify(new B());
  });
  t("super value", () => {
    let v;
    const c = {};
    function P() {
      return c;
    }
    class C extends (P as any) {
      constructor() {
        v = super();
      }
    }
    new C();
    return v === c;
  });
  t("new arrow", () => {
    new ((() => {}) as any)();
  });
  t("new method", () => {
    const o = { m() {} };
    new (o.m as any)();
  });
  t("new async", () => {
    const f = async () => {};
    new (f as any)();
  });
  t("new generator", () => {
    const f = function* () {};
    const i = new (f as any)();
  });
  t("new number", () => {
    const x: any = 1;
    new x();
  });
  t("new undefined", () => {
    const x: any = undefined;
    new x();
  });
  t("extends generator", () => {
    const f: any = function* () {};
    try {
      class A extends f {}
    } catch (e) {
      return e.name;
    }
  });
  t("later parameter", () => (function (x = y, y?) {})());
  let inHead;
  for (const x in {
    i: (inHead = () => {
      typeof x;
    }),
  });
  t("loop head", inHead);
  t("template strings", () => {
    const all = [];
    const tag = (it) => {
      all.push(it);
    };
    function same() {
      tag`a${1}b`;
    }
    same();
    same();
    return all[0] === all[1];
  });
}
