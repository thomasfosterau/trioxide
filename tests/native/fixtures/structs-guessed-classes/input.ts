// Functions that can get any value, and use it like only one class of the program: they get a
// second copy for its instances. What they do with other values must stay the same.
import { Even, Log, Loud, Renderer } from './renderer.js';

const hidden: (value: any) => any = (globalThis as any).nothing ?? ((value: any) => value);

function row(renderer: any, props: any): void {
  renderer.component((inner: any) => {
    const { name } = props;
    inner.push(`<td>${name}</td>`);
    inner.push('<b>');
  });
}

function several(renderer: any, log: any, count: number): string {
  if (count === 0) return log.note('none');
  for (let i = 0; i < count; i++) renderer.component((it: any) => { it.push(String(i)); });
  return log.note(`${count} of ${renderer.depth}`);
}

const changed = (renderer: any): string => {
  renderer.component((it: any) => { it.push('first'); });
  renderer = { component: () => 'own' };
  return renderer.component();
};

function halve(it: any): number {
  return it.halved();
}

/** Its own variable has the name of the class. */
function shadowed(it: any, Renderer: string): string {
  it.component((inner: any) => { inner.push(Renderer); });
  return Renderer;
}

function withArguments(renderer: any): number {
  renderer.component(() => {});
  return arguments.length;
}

function hoisted(renderer: any): string {
  renderer.component((it: any) => { it.push(before()); });
  function before(): string {
    return `before ${last}`;
  }
  var last = 'value';
  return before();
}

function* steps(renderer: any): Generator<number> {
  yield renderer.depth;
  renderer.component(() => {});
  yield renderer.depth;
}

async function later(renderer: any): Promise<string> {
  return renderer.later(async (it: any) => {
    it.push('one');
    await null;
    it.push('two');
  });
}

function missing(renderer: any): string {
  try {
    renderer.component(1);
    return 'called';
  } catch (error) {
    return (error as Error).constructor.name;
  }
}

/** Code that knows the class. Without it, the class would stay an ordinary object. */
function known(): string {
  const renderer = new Renderer();
  const log = new Log();
  renderer.push('a').push('b').push('c');
  renderer.component((it) => { it.push('d').push('e').push('f'); });
  renderer.component((it) => { it.push('g').component((it) => { it.push('h'); }); });
  log.push('a').push('b').push('c').push('d');
  return `${log.note('known')} ${log.note('again')} ${renderer.depth} ${renderer.text()} ${log.lines.join()}`;
}

/** Another object with the same methods, that only says so when asked. */
function lookalike(): any {
  const seen: string[] = [];
  const members = new Map<unknown, unknown>([
    ['depth', 'none'],
    ['component', (body: any) => { body(it); }],
    ['push', (text: string) => { seen.push(text); }],
    ['text', () => seen.join('+')],
    ['later', async (body: any) => {
      await body(it);
      return seen.join('|');
    }],
  ]);
  const it: any = new Proxy({}, { get: (_, name) => members.get(name) });
  return it;
}

export async function main(): Promise<string> {
  const lines: string[] = [known()];
  for (const kind of ['class', 'other', 'subclass']) {
    const it = kind === 'class' ? hidden(new Renderer())
      : kind === 'other' ? hidden(lookalike()) : hidden(new Loud());
    row(it, { name: 'a' });
    row(it, { name: 'b' });
    lines.push(several(it, hidden(new Log()), 2), several(it, hidden(new Log()), 0));
    lines.push(several(it, { note: (text: string) => `other ${text}` }, 1));
    lines.push(changed(it), shadowed(it, 'text'), String(withArguments(it)), hoisted(it));
    lines.push([...steps(it)].join());
    lines.push(await later(it), missing(it));
    lines.push(it.text());
  }
  for (const wrong of [null, undefined, 1, 'text', {}]) {
    lines.push(missing(hidden(wrong)));
  }
  lines.push(String(halve(hidden(new Even(8)))));
  lines.push(String(halve(hidden({ halved: () => 'own' }))), String(2 instanceof (Even as any)));

  // A method that one instance has for itself.
  const own = hidden(new Renderer());
  own.component = (body: (it: any) => void) => body({ push: (text: string) => lines.push(text) });
  row(own, { name: 'own' });
  return lines.join('\n');
}
