// @ts-nocheck
// The order in which parts of expressions run, and what throws before what. Test262 found these.

function t(name, run) {
  try {
    console.log(name, run());
  } catch (error) {
    console.log(name, error.name, error.message);
  }
}

export function main() {
  const key = {
    toString() {
      throw new Error("key");
    },
  };
  const nul = null;
  t("compound", () => {
    nul[key] += 1;
  });
  t("logical", () => {
    nul[key] &&= 1;
  });
  t("update", () => {
    nul[key]++;
  });
  t("assign", () => {
    nul[key] = 1;
  });
  t("assign rhs", () => {
    nul[key] = (() => {
      throw new Error("rhs");
    })();
  });
  function* g() {
    [{}[yield]] = {
      [Symbol.iterator]() {
        return {
          next() {
            return { done: false };
          },
          return() {
            throw new Error("ret");
          },
        };
      },
    };
  }
  t("gen", () => {
    const i = g();
    i.next();
    return JSON.stringify(i.return(5));
  });
  function* g2() {
    [{} = yield] = {
      [Symbol.iterator]() {
        return {
          next() {
            return { done: false };
          },
          return() {
            return null;
          },
        };
      },
    };
  }
  t("gen2", () => {
    const i = g2();
    i.next();
    return JSON.stringify(i.return(5));
  });
  class B {
    constructor() {
      throw new Error("base");
    }
  }
  class D extends B {
    constructor() {
      return super[super()];
    }
  }
  t("super", () => new D());
  class SK extends class {} {
    m() {
      super[key] = (() => {
        throw new Error("rhs");
      })();
    }
  }
  t("super3", () => new SK().m());
  t("heritage", () => {
    let s;
    class C extends ((s = () => {
      C = null;
    }),
    Object) {}
    s();
  });
  t("forin", () => {
    let p;
    for (let x in { i: (p = () => typeof x) });
    return p();
  });
  t("forof", () => {
    let p;
    for (let x of [(p = () => x)]);
    return p();
  });
  let fn;
  fn = function () {};
  console.log(JSON.stringify(fn.name));
  t("static proto", () => {
    const x = "prototype";
    return class {
      static [x] = 42;
    };
  });
  t("static proto2", () => {
    const x = "prototype";
    return class {
      static [x]() {}
    };
  });
  t("new gen decl", () => {
    function* g() {}
    return new g();
  });
  t("destr order", () => {
    let l = [];
    ({ [(l.push("sk"), "a")]: { get t() {} }[(l.push("tk"), "x")] } = {
      get a() {
        l.push("get");
      },
    });
    return l.join();
  });
  function classes() {
    t("static", () => {
      (0,
        class {
          static ["prototype"];
        });
    });
    t("static1", () => {
      (0,
        class {
          static ["prototype"] = 1;
        });
    });
    t("static2", () => {
      class A {
        static ["prototype"];
      }
    });
    t("static3", () => {
      class A {
        static ["prototype"]() {}
      }
    });
    t("decl", () => {
      class A {
        static m() {
          A = 1;
        }
      }
      A.m();
    });
    t("decl2", () => {
      class A {
        static m() {
          A++;
        }
      }
      A.m();
    });
    t("decl3", () => {
      class A {
        static m() {
          [A] = [1];
        }
      }
      A.m();
    });
    t("decl4", () => {
      class A {}
      A = 1;
      return A;
    });
    t("expr", () => {
      const B = class A {
        static m() {
          return (A = 1);
        }
      };
      B.m();
    });
    t("expr2", () => {
      const B = class A {
        static m() {
          A += 1;
        }
      };
      B.m();
    });
    t("expr3", () => {
      const B = class A {
        static m() {
          A ??= 1;
          return 5;
        }
      };
      return B.m();
    });
    class T {}
    t("top", () => {
      T = 5;
      return T;
    });
    class U {
      static m() {
        U = 5;
      }
    }
    t("top2", () => U.m());
    class W {
      constructor() {
        this.a = 1;
        W = 5;
      }
    }
    t("top3", () => new W());
    class B {
      constructor() {
        this.k = 1;
      }
    }
    t(
      "super call",
      () =>
        new (class extends B {
          constructor() {
            super[super().k];
          }
        })(),
    );
    t(
      "super arrow",
      () =>
        new (class extends B {
          constructor() {
            (() => super[super().k])();
          }
        })(),
    );
    t(
      "super put",
      () =>
        new (class extends B {
          constructor() {
            super[super().k] = 1;
          }
        })(),
    );
    t(
      "super method",
      () =>
        new (class extends B {
          constructor() {
            super.x();
          }
        })(),
    );
    t(
      "super prop",
      () =>
        new (class extends B {
          constructor() {
            super.x;
          }
        })(),
    );
    t(
      "super key",
      () =>
        new (class extends B {
          constructor() {
            super();
            super[key] = (() => {
              throw new Error("rhs");
            })();
          }
        })(),
    );
    t(
      "super del2",
      () =>
        new (class extends B {
          constructor() {
            super();
            delete super.x;
          }
        })(),
    );
    t("null", () => {
      null[key];
    });
    t("null2", () => {
      (void 0)[key];
    });
    t("null3", () => {
      null[key]();
    });
    t("null4", () => {
      (void 0)[key] = 1;
    });
    t("null6", () => {
      let u;
      u[Symbol.iterator] = 1;
    });
    t("null7", () => {
      let u;
      u[
        {
          toString() {
            return "a";
          },
        }
      ] = 1;
    });
    t("null8", () => {
      let u;
      u[[1, 2]];
    });
    t("order", () => {
      let l = [];
      ({ [(l.push("sk"), "a")]: { get t() {} }[(l.push("tk"), "x")] } = {
        get a() {
          l.push("get");
        },
      });
      return l.join();
    });
    t("order2", () => {
      let l = [];
      ({ a: (l.push("t"), {}).x } = {
        get a() {
          l.push("get");
        },
      });
      return l.join();
    });
    t("order3", () => {
      let l = [];
      ({
        a: (l.push("t"), {})[
          {
            toString() {
              l.push("tk");
              return "a";
            },
          }
        ] = (l.push("d"), 1),
      } = {
        get a() {
          l.push("get");
        },
      });
      return l.join();
    });
    t("order4", () => {
      let l = [];
      [(l.push("t"), {}).x] = {
        [Symbol.iterator]() {
          l.push("it");
          return {
            next() {
              l.push("n");
              return { done: true };
            },
          };
        },
      };
      return l.join();
    });
    t("order5", () => {
      let l = [];
      [...(l.push("t"), {}).x] = {
        [Symbol.iterator]() {
          l.push("it");
          return {
            next() {
              l.push("n");
              return { done: true };
            },
          };
        },
      };
      return l.join();
    });
    t("order6", () => {
      let l = [];
      ({ ...(l.push("t"), {}).x } = {
        get b() {
          l.push("b");
        },
      });
      return l.join();
    });
  }
  classes();
  function patterns() {
    const it = (log, ret) => ({
      [Symbol.iterator]() {
        return {
          next() {
            log.push("n");
            return { done: false, value: undefined };
          },
          return() {
            log.push("r");
            return ret();
          },
        };
      },
    });
    function run(g) {
      const log = [];
      try {
        const i = g(log);
        i.next();
        log.push(JSON.stringify(i.return(5)));
      } catch (e) {
        log.push(e.message);
      }
      return log.join();
    }
    t("decl", () =>
      run(function* (l) {
        const [a = yield 1] = it(l, () => ({}));
      }),
    );
    t("decl err", () =>
      run(function* (l) {
        const [a = yield 1] = it(l, () => {
          throw new Error("x");
        });
      }),
    );
    t("nested", () =>
      run(function* (l) {
        const [
          [a = yield 1] = it(l, () => {
            throw new Error("in");
          }),
        ] = it(l, () => {
          throw new Error("out");
        });
      }),
    );
    t("rest", () =>
      run(function* (l) {
        let o;
        [...o[yield]] = it(l, () => null);
      }),
    );
    t("throw", () => {
      const l = [];
      const i = (function* () {
        const [a = yield 1] = it(l, () => {
          throw new Error("x");
        });
      })();
      i.next();
      try {
        i.throw(new Error("t"));
      } catch (e) {
        l.push(e.message);
      }
      return l.join();
    });
    t("param", () => {
      const l = [];
      const f = function* () {
        for (const [a = yield 1] of [it(l, () => null)]);
      };
      const i = f();
      i.next();
      try {
        i.return(1);
      } catch (e) {
        l.push(e.message);
      }
      return l.join();
    });
    t("finally", () =>
      run(function* (l) {
        try {
          const [a = yield 1] = it(l, () => null);
        } finally {
          l.push("f");
        }
      }),
    );
    t("delegate", () =>
      run(function* (l) {
        const [a = yield* [1, 2]] = it(l, () => null);
      }),
    );
    (async () => {
      const l = [];
      const i = (async function* () {
        const [a = yield 1] = it(l, () => null);
      })();
      await i.next();
      try {
        await i.return(1);
      } catch (e) {
        l.push(e.message);
      }
      console.log(l.join());
    })();
    let a, b;
    [a = function () {}, b = function () {}] = [];
    console.log(JSON.stringify([a.name, b.name]));
    ({ x: a = () => {}, y: b = () => {} } = {});
    console.log(JSON.stringify([a.name, b.name]));
  }
  patterns();
  setters();
  t("ushr", () => {
    0n >>>
      {
        [Symbol.toPrimitive]() {
          throw new Error("p");
        },
      };
  });
  t(
    "ushr2",
    () =>
      0n >>>
      {
        [Symbol.toPrimitive]() {
          return 1n;
        },
      },
  );
  t("ushr3", () => 1n >>> 1);
}

class Parent {
  static method() {
    return 1;
  }
  static get x() {
    return 2;
  }
}
class Child extends Parent {
  static set x(v) {
    console.log(v, super.x, super.method());
  }
  static get y() {
    return super.x;
  }
  static z() {
    return super.x;
  }
}
class Other extends Parent {
  static set x(v) {
    console.log(super.x);
  }
}
function setters() {
  console.log((Child.x = 3), Child.y, Child.z(), Child.x);
  Other.x = 1;
}
