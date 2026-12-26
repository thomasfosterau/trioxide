// Methods of a class get instances of its parent, which lack its private members, or of another
// class that extends it.
class Parent {
  #name = 'parent';
  name(): string {
    return this.#name;
  }
}
class Child extends Parent {
  #name = 'child';
  #secret(): string {
    return `secret of ${this.#name}`;
  }
  get #shown(): string {
    return `shown ${this.#name}`;
  }
  own(): string {
    return this.#secret() + this.#shown;
  }
}
class Grandchild extends Child {
  extra = 1;
}
class Sibling extends Parent {
  extra = 2;
}

function call(method: Function, value: unknown): string {
  try {
    return method.call(value);
  } catch (error) {
    return error instanceof TypeError ? 'TypeError' : 'another error';
  }
}

export function main(): void {
  for (const it of [new Parent(), new Child(), new Grandchild(), new Sibling(), {}, null]) {
    console.log(call(Parent.prototype.name, it), call(new Child().own, it));
  }
}
