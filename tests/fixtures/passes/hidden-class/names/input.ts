// Only properties whose names are identifiers can be declared as fields.

class Named {
  kept = 1;
}

class Methods {
  #method(): number {
    return 7;
  }
  write(): string {
    try {
      (this as any).#method = 1;
    } catch (error) {
      return String(error);
    }
    return 'written';
  }
  read(): number {
    return this.#method();
  }
}

export function main(): void {
  const named = new Named() as any;
  named['a-b'] = 2;
  named['#c'] = 3;
  named['d'] = 4;
  console.log(named.kept, named['a-b'], named['#c'], named.d);
  const methods = new Methods();
  console.log(methods.write(), methods.read());
}
