// Chains of property reads look at what is in between where it is stored, so nothing may change
// it while they do.
import { current, replaceCurrent, settled } from './late.js';

const lines: string[] = [];
const say = (...values: unknown[]) => lines.push(values.map(String).join(' '));

function attempt(name: string, run: () => unknown): void {
	try {
		say(name, run());
	} catch (error) {
		say(name, (error as Error).name, (error as Error).message);
	}
}

const any = (value: unknown): any => value;

// A getter that frees the object that it was reached through.
let holder: any = { a: { b: 1 } };
function freeing(): void {
	const make = () => {
		const owner: any = { name: 'owner', deep: { text: ['long', 'enough'].join(' ') } };
		Object.defineProperty(owner, 'gone', {
			get() {
				holder = { a: { gone: { deep: { text: 'new' } } } };
				return this.deep;
			},
		});
		return owner;
	};
	holder = { a: make() };
	say(holder.a.gone.text, holder.a.gone.deep.text);
	holder = [[make()]];
	say(holder[0][0].gone.text.length, Array.isArray(holder));
	holder = { a: make() };
	say(holder.a.gone.text === 'long enough', holder.a.gone.deep.text === 'new');
	holder = { a: make() };
	if (holder.a.gone) say('truthy');
	holder = { a: make() };
	say(typeof holder.a.gone === 'object', holder.a.gone.deep !== undefined);
}

// One in a prototype, and one that a class inherits.
class Base {
	parts = [{ size: 1 }, { size: 2 }];
	get first(): any {
		const [first] = this.parts;
		this.parts = [];
		return first;
	}
}
class Derived extends Base {}

function inherited(): void {
	const list = any([new Derived(), new Derived()]);
	say(list[0].first.size, list[0].parts.length, list[1].parts[1].size, list[1].first.size);
	const child = any(Object.create({ options: { depth: { level: 3 } } }));
	const wrapper = { child };
	for (let round = 0; round < 3; round++) {
		say(wrapper.child.options.depth.level, wrapper.child.missing);
		if (round === 0) Object.getPrototypeOf(child).options = { depth: { level: 4 } };
		if (round === 1) child.options = { depth: { level: 5 } };
	}
}

function proxies(): void {
	const log: string[] = [];
	const watch = (value: any): any =>
		new Proxy(value, {
			get(target, key, receiver) {
				log.push(String(key));
				const found = Reflect.get(target, key, receiver);
				return typeof found === 'object' ? watch(found) : found;
			},
		});
	const outer = any({ watched: watch({ a: [{ b: 1 }, { b: 2 }] }) });
	let total = 0;
	for (let i = 0; i < outer.watched.a.length; i++) total += outer.watched.a[i].b;
	say(total, log.join());
}

function missing(): void {
	const object = any({ a: { b: null }, list: [undefined, , 1] });
	attempt('undefined', () => object.x.y.z);
	attempt('null', () => object.a.b.c);
	attempt('element', () => object.list[0].x);
	attempt('hole', () => object.list[1].x);
	attempt('past the end', () => object.list[9].x);
	attempt('index of nothing', () => object.none[0].x);
	attempt('number', () => object.list[2].x);
	attempt('call', () => object.a.b());
	attempt('optional', () => object.a?.b?.c.d.e);
	attempt('optional element', () => object.list?.[2].toFixed(1));
	attempt('optional missing', () => object.nothing?.b.c);
	say(object.a.b === null, object.a.b == null, object.a.c === undefined, object.a.b !== undefined);
	say(!object.a.b, !!object.list[2], typeof object.list[0], object.list.length);
}

function kinds(): void {
	const named = any(function named(_a: unknown, _b: unknown) {});
	const object = any({
		text: { of: 'text' },
		big: { of: 10n },
		named,
		bytes: new Uint8Array([4, 5]),
		map: new Map([['k', { v: 1 }]]),
		[1]: { 2: 'numbers' },
		'-1': { of: 'negative' },
	});
	say(object.text.of.length, object.text.of[1], object.text.of.at(-1), object.big.of);
	say(object.named.name, object.named.length, object.named.name.length, object.named.prototype !== undefined);
	say(object.bytes[1], object.bytes.length, object.bytes[2], object.map.get('k').v, object.map.size);
	say(object[1][2], object[-1].of, object['text']['of']);
	const key = { toString: () => ((object.text = { of: 'changed' }), 'of') };
	say(object.text[key as any], object.text[key as any]);
}

// What an index does comes between its object and the element.
function order(): void {
	let list = any([{ v: 'old' }, { v: 'other' }]);
	let i = 0;
	const replace = () => {
		list = [{ v: 'new' }, { v: 'newer' }];
		return 0;
	};
	say(list[replace()].v, list[0].v, list[i++].v, list[i].v);
	const box = any({ list });
	const drop = () => {
		box.list = undefined;
		return 1;
	};
	say(box.list[drop()].v, box.list);
	let cursor: any = { next: { next: { value: 3 } }, value: 1 };
	say((cursor = cursor.next.next).value, cursor.value);
	const matches = any({ a: { b: 1 } });
	const change = () => ((matches.a = { b: 2 }), 1);
	say(matches.a.b === change(), matches.a.b === change());
}

function modules(): void {
	say(settled.inner.value, settled.inner.list[1].name, current.inner.value);
	const old = replaceCurrent(2);
	say(old.value, current.inner.value);
	const add = (value: any, _replaced: unknown) => value.inner.value + current.inner.value;
	say(add(current, replaceCurrent(3)));
}

attempt('early', () => later.a.b);
attempt('early function', () => readLater());
function readLater(): unknown {
	return later.a.b;
}
const later: any = { a: { b: 'later' } };
var loose: any = { a: { b: 'loose' } };
function reassign(value: any): string {
	loose = { a: { b: 'assigned' } };
	return value.a.b + loose.a.b;
}

function churn(): number {
	let sum = 0;
	const rows = any(Array.from({ length: 50 }, (_, id) => ({ id, cell: { value: { n: id } } })));
	for (let round = 0; round < 4; round++) {
		for (let i = 0; i < rows.length; i++) {
			sum += rows[i].cell.value.n;
			if (rows[i].cell.value.n % 2) rows[i] = { id: i, cell: { value: { n: i + 1 } } };
		}
	}
	return sum;
}

export function main(): void {
	freeing();
	inherited();
	proxies();
	missing();
	kinds();
	order();
	modules();
	say(later.a.b, readLater(), reassign(loose), loose.a.b, churn());
	Object.defineProperty(Object.prototype, 'missing', {
		configurable: true,
		get() {
			return { found: this.a.b };
		},
	});
	say(any({ in: { a: { b: 'patched' } } }).in.missing.found, any({ in: later }).in.missing.found);
	delete (Object.prototype as any).missing;
	say(any({ in: later }).in.missing);
	console.log(lines.join('\n'));
}
