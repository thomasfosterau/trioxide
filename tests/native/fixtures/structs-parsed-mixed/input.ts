// Unions of primitive values and objects from `JSON.parse`, also in types that contain themselves.

/** A document, whose nodes contain nodes. */
interface Element {
  tag: string;
  id?: string | number;
  children: (Element | string)[];
}

function text(node: Element | string): string {
  if (typeof node === 'string') return node.toUpperCase();
  let all = '';
  for (const child of node.children) all += text(child);
  return `<${node.tag}${node.id === undefined ? '' : `#${node.id}`}>${all}`;
}

const DOCUMENT = `{"tag":"p","children":["a",{"tag":"b","id":"x","children":[]},
  {"children":["\\u00e9\\n",{"tag":"i","id":3,"children":["deep"]}],"tag":"u"}, "€"]}`;

/** Settings, where most have a short form. */
interface Config {
  name: string | { first: string; last?: string };
  files: string | string[];
  level: number | boolean | { value: number } | null;
  retry?: false | { times: number };
}

function config(it: Config): string {
  const name = typeof it.name === 'string' ? it.name : `${it.name.first} ${it.name.last ?? '-'}`;
  const files = Array.isArray(it.files) ? it.files.join('+') : it.files;
  let level: string;
  if (it.level === null) level = 'none';
  else if (typeof it.level === 'object') level = `(${it.level.value})`;
  else if (typeof it.level === 'number') level = it.level.toFixed(1);
  else level = it.level ? 'on' : 'off';
  const retry = it.retry ? it.retry.times : 0;
  return `${name}|${files}|${level}|${retry}`;
}

const CONFIGS = `[
  {"name":"a","files":"x.ts","level":1},
  {"name":{"first":"b"},"files":["y","z"],"level":true,"retry":false},
  {"retry":{"times":3},"level":{"value":2.5},"files":[],"name":{"last":"c","first":"b"}},
  {"name":"","files":"","level":null}
]`;

/** Kinds of nodes that contain each other. */
type Expression =
  | number
  | { kind: 'negate'; of: Expression }
  | { kind: 'add' | 'multiply'; left: Expression; right: Expression };

function evaluate(it: Expression): number {
  if (typeof it === 'number') return it;
  switch (it.kind) {
    case 'negate':
      return -evaluate(it.of);
    case 'add':
      return evaluate(it.left) + evaluate(it.right);
    case 'multiply':
      return evaluate(it.left) * evaluate(it.right);
  }
}

const EXPRESSION = `{"kind":"add","left":1.5,"right":{"kind":"multiply",
  "left":{"kind":"negate","of":3},"right":{"kind":"add","left":-4,"right":2}}}`;

/** A list that ends in `null`, and one of lists. */
interface Link {
  value: number;
  next: Link | null;
}
type Nested = (number | Nested)[];

function flat(list: Nested): number[] {
  const all: number[] = [];
  for (const it of list) {
    if (typeof it === 'number') all.push(it);
    else for (const inner of flat(it)) all.push(inner);
  }
  return all;
}

/** The whole result can be either. */
function message(source: string): string {
  const it = JSON.parse(source) as string | { message: string };
  return typeof it === 'string' ? `text ${it}` : `object ${it.message}`;
}

/** What comes from a text and what the program makes are in one list. */
function together(): string {
  const all = JSON.parse('["p",{"tag":"q","children":["r"]}]') as (Element | string)[];
  all.push({ tag: 's', children: ['t', all[1]] }, 'v');
  const first = all[1];
  if (typeof first !== 'string') {
    first.children.push('w');
    first.tag = 'z';
  }
  return all.map(text).join(' ');
}

/** `&&` and conditions with only one of both Booleans. */
function options(isOn: boolean, it: true | { depth: number }): string {
  const own = isOn && { depth: 5 };
  const depth = it === true ? 'all' : it.depth;
  return `${depth} ${own ? own.depth : 'off'} ${own === false}`;
}

/** Told apart by what they have. */
type Outcome =
  | { value: { total: number } | string; warning?: string | null }
  | { error: string; code: number }
  | { redirect: Outcome };

function outcome(it: Outcome): string {
  if ('error' in it) return `${it.code} ${it.error}`;
  if ('redirect' in it) return `> ${outcome(it.redirect)}`;
  const value = typeof it.value === 'string' ? it.value : it.value.total;
  return 'warning' in it ? `${value} (${it.warning})` : `${value}`;
}

const OUTCOMES = `[{"value":"a"},{"value":{"total":2},"warning":"w"},{"code":5,"error":""},
  {"redirect":{"redirect":{"value":"b","warning":null}}}]`;

function thrown(run: () => string): string {
  try {
    return run();
  } catch (error) {
    return (error as Error).name;
  }
}

export function main(): void {
  console.log(text(JSON.parse(DOCUMENT) as Element));
  console.log((JSON.parse(CONFIGS) as Config[]).map(config).join('\n'));
  const expression: Expression = JSON.parse(EXPRESSION);
  console.log(evaluate(expression), evaluate(JSON.parse(' 7 ') as Expression));

  let sum = 0;
  let link = JSON.parse('{"value":1,"next":{"next":{"value":4,"next":null},"value":2}}') as Link | null;
  while (link !== null) {
    sum += link.value;
    link = link.next;
  }
  console.log(sum, flat(JSON.parse('[1,[2,[],[3,[[4]]]],5]') as Nested).join());

  console.log(message('"a"'), message('{"message":"b"}'), together());
  console.log((JSON.parse(OUTCOMES) as Outcome[]).map(outcome).join());
  const both = JSON.parse('[true,{"depth":2}]') as (true | { depth: number })[];
  console.log(both.map((it, index) => options(index === 0, it)).join());
  console.log(thrown(() => message('{"message":')), thrown(() => message('')));
}
