// Values that are a primitive value or an object.
interface Element { tag: string; children: Node[] }
type Node = string | Element;

function element(tag: string, children: Node[]): Element {
  return { tag, children };
}

function render(node: Node): string {
  if (typeof node === 'string') return node;
  let out = '<' + node.tag + '>';
  for (const child of node.children) out += render(child);
  return out + '</' + node.tag + '>';
}

function count(node: Node): number {
  return typeof node !== 'string' ? node.children.reduce((sum, it) => sum + count(it), 1) : node.length;
}

function build(depth: number): Element {
  const children: Node[] = [];
  for (let i = 0; i < 3; i++) children.push(depth > 0 && i % 2 === 0 ? build(depth - 1) : 'text' + i);
  return element('p', children);
}

// Numbers, with fields that nothing changes.
interface Pair { left: Pair | number; right: Pair | number }

function sum(it: Pair | number): number {
  return typeof it === 'number' ? it : sum(it.left) + sum(it.right);
}

function pairs(depth: number): Pair | number {
  return depth === 0 ? 1 : { left: pairs(depth - 1), right: depth };
}

// All primitive values that such a union can have, `null` and `undefined`.
interface Box { value: number }
type Any = Box | string | number | boolean | null | undefined;

function show(it: Any): string {
  if (it == null) return 'nullish ' + String(it);
  if (typeof it === 'boolean') return it ? 'yes' : 'no';
  switch (typeof it) {
    case 'number':
      return it.toFixed(1);
    case 'string':
      return it.toUpperCase();
  }
  if (typeof it === 'object') it.value++;
  return 'box ' + it.value;
}

function kind(it: Any): string {
  return typeof it;
}

function isTruthy(it: Any): boolean {
  if (it) return true;
  return !!it;
}

function same(a: Any, b: Any): string {
  return `${a === b} ${a !== b} ${a === null} ${b === undefined} ${a == null} ${b != undefined}`;
}

function orBox(it: Any, other: Box): Any {
  return it ?? other;
}

function truthyOr(it: Any): Any {
  return it || 'other';
}

function onlyIf(isOn: boolean, it: Any): Any {
  return isOn && it;
}

// Instances of a class, and fields that change.
class Style {
  name: string;
  color: string;
  parent: Style | string;
  constructor(name: string, color: string, parent: Style | string) {
    this.name = name;
    this.color = color;
    this.parent = parent;
  }
  line(): string {
    const parent = this.parent;
    return this.name + ':' + this.color + (parent instanceof Style ? '<' + parent.name : '<' + parent.length);
  }
}

function colorOf(style: Style | string): string {
  if (style instanceof Style) return style.color;
  return style.toLowerCase();
}

function styles(): void {
  const base = new Style('base', 'red', 'none');
  const other = new Style('other', 'blue', base);
  console.log(colorOf(base), colorOf('GREEN'), base.line(), other.line());
  other.parent = 'text';
  console.log(other.line());
  // A cycle, for the collector.
  for (let i = 0; i < 1000; i++) {
    const one = new Style('one', 'a', '');
    const two = new Style('two', 'b', one);
    one.parent = two;
    if (i === 999) console.log(one.line(), two.line());
  }
}

// Lists as the objects.
type Words = string | string[];

function words(it: Words): number {
  if (Array.isArray(it)) return it.length;
  return it.split(' ').length;
}

function first(it: Words): string {
  if (typeof it === 'string') return it.charAt(0);
  if (it.length === 0) return '';
  return it[0];
}

// Lists, Maps and callbacks that hold unions.
function collections(): void {
  const box: Box = { value: 7 };
  const all: Any[] = [box, 'text', 3, true, false, null, undefined, '', 0, NaN];
  console.log(all.map(show).join(' | '));
  console.log(all.map(kind).join(' '), all.map(isTruthy).join(' '));
  console.log(all.length, all.indexOf(box), all.includes(NaN), all.indexOf('text'), all.includes('no'));
  const last = all.pop();
  console.log(typeof last, all.length, show(all.at(-1)), show(all[99]));
  all[1] = box;
  all.unshift(2);
  console.log(all.slice(0, 3).map(show).join(), all.filter((it) => typeof it === 'string').length);
  const found = all.find((it) => typeof it === 'object' && it !== null);
  console.log(show(found), box.value);
  const byName = new Map<string, Any>([['a', box]]);
  byName.set('b', 'bee').set('c', 5);
  for (const [name, it] of byName) console.log(name, show(it));
  console.log(show(byName.get('a')), show(byName.get('d')), byName.size);
}

function comparisons(): void {
  const box: Box = { value: 1 };
  const twin: Box = { value: 1 };
  console.log(same(box, box), same(box, twin), same('a', 'a'), same(null, undefined), same(NaN, NaN), same(0, -0));
  console.log(show(orBox(null, box)), show(orBox(0, box)), show(truthyOr('')), show(truthyOr(box)));
  console.log(show(onlyIf(true, box)), show(onlyIf(false, box)), box.value);
}

// The program finds things out in more ways.
function describe(it: string | Box | undefined): string {
  if (!it) return 'nothing';
  const later = () => (typeof it === 'string' ? it + '!' : it.value + '?');
  if (typeof it === 'string' && it.length > 3) return 'long ' + it;
  if (typeof it === 'string' || it.value > 5) return 'short or big ' + later();
  return 'small ' + it.value;
}

function firstText(all: (string | Box)[]): string {
  for (const it of all) {
    if (typeof it !== 'string') continue;
    return it;
  }
  return 'none';
}

const top: Node = Math.random() > 2 ? 'text' : element('top', ['a', element('b', []), 'c']);

function topTag(): string {
  return typeof top === 'string' ? top : top.tag;
}

// Each of the Booleans is a case of its own.
function flagged(it: Box | boolean): string {
  return it === true ? 'yes' : it === false ? 'no' : `${it.value}`;
}

// What is written and printed, which nothing changes.
interface Leaf { size: number }
interface Row { name: string | null; content: Leaf | string | number | undefined; all: (Leaf | boolean)[] }

function row(name: string | null, content: Leaf | string | number | undefined): Row {
  return { name, content, all: [{ size: 1 }, true, { size: 2 }] };
}

function printed(): void {
  const leaf: Leaf = { size: 3 };
  const rows = [row('a', leaf), row(null, 'text'), row('c', 4), row('d', undefined)];
  console.log(JSON.stringify(rows));
  console.log(JSON.stringify(rows[1], null, 2));
  console.log(rows[0], rows[3]);
}

// A long chain, which is freed without overflowing the stack.
function chain(): number {
  let it: Pair | number = 0;
  for (let i = 0; i < 300000; i++) it = { left: it, right: i };
  const last = it;
  return typeof last === 'number' ? last : last.right === 299999 ? 1 : 2;
}

export function main(): void {
  const tree = build(3);
  console.log(render(tree).length, count(tree), render('only text'), render(build(0)));
  console.log(sum(pairs(100)), sum(5));
  styles();
  console.log(words('a b c'), words(['a', 'b']), first('xyz'), first(['one', 'two']), first([]));
  collections();
  comparisons();
  console.log(describe(undefined), describe(''), describe('abc'), describe('abcd'), describe({ value: 9 }), describe({ value: 2 }));
  console.log(firstText([{ value: 1 }, 'yes', 'no']), firstText([{ value: 1 }]), topTag(), chain());
  console.log(flagged(true), flagged(false), flagged({ value: 7 }));
  printed();
}
