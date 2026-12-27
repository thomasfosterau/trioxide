// Untyped code that reads and calls the same names of typed instances, while what is there changes.

class Out {
  parts: string[] = [];
  size = 0;
  note?: string;
  static made = 0;
  constructor() {
    Out.made++;
  }
  get length(): number {
    return this.parts.length;
  }
  push(text: string): number {
    this.parts.push(text);
    this.size += text.length;
    return this.size;
  }
  reset(): void {
    this.parts.length = 0;
    this.size = 0;
  }
  add(other: Out): void {
    this.push(other.parts.join(''));
    other.reset();
  }
}

class Loud extends Out {
  override push(text: string): number {
    return super.push(text + '!');
  }
}

function typed(): number {
  const a = new Out();
  const b = new Loud();
  for (let i = 0; i < 5; i++) {
    a.push('q');
    b.push('r');
    b.add(a);
    a.add(b);
  }
  return a.size + b.size + a.length;
}

/** Each read and call here sees all kinds of objects. */
function use(out: any): any {
  const before = [out.note, out.size, out.missing, out.length, typeof out.push];
  const results = [out.push('abc'), out.push('d')];
  return [...before, ...results, out.size, out.note, out.length].map(String).join(' ');
}

const untyped: any = [use];

export function main() {
  const results: unknown[] = [typed()];
  const run = (it: any) => {
    for (let i = 0; i < 3; i++) results.push(untyped[0](it));
  };
  const first: any = new Out();
  run(first);
  run(new Loud());
  run(['x']);
  run({ push: (text: string) => text.length, size: 'own' });
  first.note = 'noted';
  run(first);
  // Its own property hides the method of the class.
  const own: any = new Out();
  own.push = (text: string) => `own ${text}`;
  own.missing = 'found';
  run(own);
  run(new Out());
  return results.join('\n');
}
