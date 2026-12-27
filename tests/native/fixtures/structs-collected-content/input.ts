// A tree of renderers whose texts are collected in one object, by the type of each renderer.
type Kind = 'head' | 'body';
type Content = { head: string; body: string };

class Renderer {
  #out: (string | Renderer)[] = [];
  type: Kind;

  constructor(parent?: Renderer) {
    this.type = parent ? parent.type : 'body';
  }

  push(text: string): void {
    this.#out.push(text);
  }

  child(run: (renderer: Renderer) => void, type: Kind = this.type): void {
    const child = new Renderer(this);
    child.type = type;
    this.#out.push(child);
    run(child);
  }

  // Private: code that isn't typed can call the others with anything.
  #collect(content: Content = { head: '', body: '' }): Content {
    for (const item of this.#out) {
      if (typeof item === 'string') content[this.type] += item;
      else item.#collect(content);
    }
    return content;
  }

  collect(): Content {
    return this.#collect();
  }

  async collectLater(): Promise<Content> {
    await null;
    return this.collect();
  }

  // Untyped code can get what `close` gets, which one literal has fewer properties of.
  option(body: string | ((renderer: Renderer) => void), later: boolean): Promise<void> | void {
    const close = ({ head, body }: { head?: string; body: any }) => {
      this.push(`<option>${body}</option>`);
      if (head) this.child((renderer) => renderer.push(head), 'head');
    };
    if (typeof body !== 'function') return close({ body });
    const inner = new Renderer(this);
    body(inner);
    if (later) return inner.collectLater().then((content: any) => close(content));
    close(inner.collect());
  }
}

// With other operators, and names that are in variables.
const counts = { small: 0, large: 0, odd: 0 };
function count(size: number): void {
  const name: keyof typeof counts = size > 10 ? 'large' : size % 2 ? 'odd' : 'small';
  counts[name] += size;
}
const last = { small: 'none', large: 'none' };
function note(name: keyof typeof last, text: string): void {
  last[name] = text;
}

// Objects that code names properties of are taken apart.
function tally(words: string[]): Record<string, number> {
  const all: Record<string, number> = { a: 0, b: 0 };
  for (const word of words) all[word] = (all[word] ?? 0) + 1;
  return all;
}

export async function main(): Promise<void> {
  const root = new Renderer();
  root.push('<ul>');
  for (let index = 0; index < 3; index++) root.child((renderer) => renderer.push(`<li>${index}</li>`));
  root.child((renderer) => renderer.push('<title>Shop</title>'), 'head');
  root.option('plain', false);
  root.option((renderer) => {
    renderer.push('inner');
    renderer.child((it) => it.push('<meta>'), 'head');
  }, false);
  await root.option((renderer) => renderer.push('later'), true);
  const { head, body } = root.collect();
  console.log(head, body, JSON.stringify(root.collect()));

  for (const size of [1, 2, 3, 4, 20, 30]) count(size);
  note('large', 'thirty');
  console.log(counts, last);

  const { a, b, c = 10, d } = tally(['a', 'b', 'a', 'x']);
  console.log(a, b, c, d);
  const some = tally(['z']);
  const { a: first = 5, x: other = 'nothing' } = some as any;
  console.log(first, other);
  let missing: Record<string, number> | undefined = tally([]);
  if (a > 1) missing = undefined;
  try {
    const { a: never } = missing!;
    console.log(never);
  } catch (error) {
    console.log((error as Error).message);
  }
}
