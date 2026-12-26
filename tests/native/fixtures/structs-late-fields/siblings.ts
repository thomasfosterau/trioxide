// A field that instances of one class always have, and those of another get later.
class Listenable {
  listeners = new Set<() => void>();
  listen(it: () => void) {
    this.listeners.add(it);
    return this.listeners.size;
  }
}
class Early extends Listenable {
  declare options: { tag: string };
  constructor(tag: string) {
    super();
    this.options = { tag };
    this.start();
  }
  start() {
    this.options = { tag: this.options.tag + '!' };
  }
}
class Later extends Listenable {
  declare options: { tag: string };
  declare other: number;
  constructor(tag: string) {
    super();
    this.set(tag);
  }
  set(tag: string) {
    if (tag !== '') this.options = { tag };
  }
}
class Earlier extends Early {
  last = 1;
}
class Latest extends Later {
  last = 2;
  bump() {
    this.other = (this.other ?? 0) + 1;
    this.last++;
    return this.last;
  }
}
export function siblings() {
  const out: string[] = [];
  const keys = (it: any) => out.push(Object.keys(it).join() + ' ' + JSON.stringify(it));
  const a = new Early('a'),
    b = new Later('b'),
    c = new Later(''),
    d = new Earlier('d'),
    e = new Latest('');
  for (const it of [a, b, c, d, e]) {
    it.listen(() => {});
    keys(it);
  }
  a.start();
  d.start();
  keys(a);
  keys(d);
  c.set('c');
  keys(c);
  out.push(String(e.bump()));
  keys(e);
  e.set('e');
  keys(e);
  const f = new Latest('f');
  f.bump();
  keys(f);
  f.set('g');
  f.bump();
  keys(f);
  const any: any = new Earlier('h');
  any.options = { tag: 'x' };
  keys(any);
  const u: any = new Latest('');
  u.other = 5;
  keys(u);
  out.push(String('options' in u));
  u.options = { tag: 'late' };
  keys(u);
  console.log(out.join('\n'));
}
