// Unions of objects from `JSON.parse`, which are structs with the properties of all of them.

type Op =
  | { type: 'insert'; id: number; text: string; tags: string[] }
  | { type: 'move'; id: number; x: number; y: number }
  | { type: 'style'; id: number; bold: boolean; color: 'red' | 'blue' }
  | { type: 'remove'; id: number };

const OPS = `[
  {"type":"insert","id":1,"text":"hé","tags":["a","b"]},
  {"y":2.5,"x":1,"id":2,"type":"move"},
  {"type":"style","id":3,"bold":true,"color":"red"},
  {"type":"remove","id":4,"extra":{"ignored":[1,2,{}]}}
]`;

function apply(op: Op): string {
  switch (op.type) {
    case 'insert':
      return `${op.text}${op.tags.length}`;
    case 'move':
      return `${op.x + op.y}`;
    case 'style':
      return `${op.bold ? op.color : 'plain'}`;
    case 'remove':
      return `-${op.id}`;
  }
}

/** Properties of the same name with other types, which are any value. */
type Setting =
  | { kind: 'flag'; value: boolean; note?: string }
  | { kind: 'size'; value: number }
  | { kind: 'name'; value: string; note?: string | null };

function setting(it: Setting): string {
  const value = it.kind === 'flag' ? (it.value ? 'on' : 'off') : it.kind === 'size' ? (it.value * 2).toFixed(1) : it.value.toUpperCase();
  return it.kind === 'size' ? value : `${value}${it.note === undefined ? '' : `(${it.note})`}`;
}

/** Unions within unions, and `null`. */
type Reply = { ok: true; data: { rows: ({ a: number } | { b: string })[] } | null } | { ok: false; error: { code: number } };

function reply(text: string): string {
  const it = JSON.parse(text) as Reply;
  if (!it.ok) return `error ${it.error.code}`;
  if (it.data === null) return 'nothing';
  return it.data.rows.map((row) => ('a' in row ? `a${row.a}` : `b${row.b}`)).join();
}

export function main(): void {
  const ops = JSON.parse(OPS) as Op[];
  console.log(ops.map(apply).join());
  const any = ops.map((op) => op as { text?: string; x?: number; bold?: boolean });
  console.log(any.map((op) => `${op.text}${op.x}${op.bold}`).join());

  const settings: Setting[] = JSON.parse(
    '[{"kind":"flag","value":true,"note":"n"},{"kind":"size","value":2},{"kind":"name","value":"ab","note":null},{"kind":"flag","value":false}]',
  );
  console.log(settings.map(setting).join());

  console.log(reply('{"ok":true,"data":{"rows":[{"a":1},{"b":"x"}]}}'));
  console.log(reply('{"ok":true,"data":null}'), reply('{"ok":false,"error":{"code":404}}'));
}
