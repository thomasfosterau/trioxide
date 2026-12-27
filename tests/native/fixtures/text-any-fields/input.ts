// Adding to a field that can hold any value, which grows in place while it holds a String.
class Page {
  // Untyped code can put anything here.
  body: any;
  size = 0;
  constructor(body: any) { this.body = body; }
  add(text: string): void { this.body += text; this.size++; }
  tag(name: string): void { this.body += `<${name}>`; }
}
export function main(): void {
  const pages: Page[] = [];
  const loud = { toString() { console.log('asked'); return 'loud'; } };
  for (const start of ['', 'x', 7, undefined, null, loud, [1, 2]] as any[]) {
    const page = new Page(start);
    pages.push(page);
    page.add('a'); page.add('é→'); page.tag('p');
    const seen = page.body;
    page.add('b');
    console.log(page.body, seen, page.size);
  }
  try { new Page(Symbol('s')).add('x'); } catch (error) { console.log((error as Error).message); }
  const twice = new Page('ab'); pages.push(twice); twice.add(twice.body); twice.body += twice.body; console.log(twice.body);
  const long = new Page(''); pages.push(long); for (let i = 0; i < 20000; i++) long.add('item ' + i); console.log(long.body.length);
  console.log(pages.length, pages.map((page) => page.size).join());
}
