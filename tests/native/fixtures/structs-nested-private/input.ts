// Code of a nested class can use the private members of the outer class, of an object it gets.
class Setter {
  declare value: string;
  set #member(value: string) {
    this.value = value;
  }
  Inner = class {
    assign(outer: any, value: string): void {
      outer.#member = value;
    }
  };
}

class Method {
  #member(): number {
    return 1;
  }
  Inner = class {
    call(outer: any): number {
      return outer.#member();
    }
  };
}

class Field {
  #count = 4;
  Inner = class {
    next(outer: any): number {
      outer.#count++;
      outer.#count += 2;
      return outer.#count;
    }
  };
}

export function main() {
  const setter = new Setter();
  new setter.Inner().assign(setter, "set");
  const method = new Method();
  const field = new Field();
  console.log(setter.value, new method.Inner().call(method), new field.Inner().next(field));
  try {
    new setter.Inner().assign({}, "no");
  } catch (error) {
    console.log((error as Error).name);
  }
}
