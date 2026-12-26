// What callbacks of array methods get and may do, and elements and lengths of values of any type.
const show = (...values: any[]) => console.log(...values);

function mutating() {
	const list: any = [{ n: 1 }, { n: 2 }, { n: 3 }, { n: 4 }];
	// The callback removes what it has been given, and what comes later.
	show(
		list.map((it: any, index: number, all: any) => {
			if (index === 1) all.length = 2;
			all[index] = null;
			return it.n;
		}),
		list,
	);
	const grown: any = [1, 2];
	grown.forEach((it: any, _: any, all: any) => all.push(it * 10));
	show(grown);
	const kept: any = ['a', 'b', 'c'];
	show(kept.filter((it: any) => { kept.pop(); return it; }), kept);
	show(([3, 1, 2] as any).reduce((sum: any, it: any, index: number, all: any) => { all[index] = undefined; return sum + it; }, ''));
	show(([[1], [2, [3]], 4] as any).flatMap((it: any, index: number) => (index ? it : [])));
	show(([5, 6, 7] as any).find((it: any, index: number, all: any) => { all[index] = 0; return it === 6; }));
}

function receivers() {
	const self: any = { factor: 3 };
	const numbers: any = [1, 2];
	show(numbers.map(function (this: any, it: any) { return it * this.factor; }, self));
	show(numbers.some(function (this: any) { return this === self; }, self));
	const map: any = Array.prototype.map;
	show(map.call({ length: 3, 0: 'x', 2: 'z' }, (it: any, index: number, all: any) => it + index + all.length));
	show(map.call('abc', (it: any, _: any, all: any) => it + typeof all));
	const byKey: any = new Map<any, any>([['k', self]]);
	byKey.forEach(function (this: any, value: any, key: any, all: any) { show(value === self, key, all.size, this === self); }, self);
	const set: any = new Set<any>(['v']);
	set.forEach((value: any, key: any, all: any) => show(value, key, all.has(value)));
	for (const it of [undefined, null] as any[]) {
		try { numbers.map(it); } catch (error: any) { show(error.message); }
	}
}

function results() {
	const from = (constructor: any, values: any) => constructor.from(values);
	class Special extends Array {}
	const special = from(Special, [1, 2, 3]);
	const mapped = special.map((it: any) => it * 2);
	show(mapped instanceof Special, mapped.length, special.filter((it: any) => it > 1) instanceof Special);
	class Frozen extends Array {
		static get [Symbol.species](): any { return function () { return Object.freeze([]); }; }
	}
	try { from(Frozen, [1]).map((it: any) => it); } catch (error: any) { show(error.constructor.name); }
	const lengths: any[] = [];
	class Odd extends Array {
		static get [Symbol.species](): any {
			return function (length: any) { lengths.push(length); return Object.defineProperty({}, 0, { get: () => 'getter' }); };
		}
	}
	try { from(Odd, [1, 2]).map((it: any) => it); } catch (error: any) { show(error.constructor.name, lengths); }
	const holes: any = ([1, , 3] as any).map((it: any) => it + 1);
	show(holes, 1 in holes, holes.length);
}

function throwing() {
	const reason = { why: 'thrown as it is' };
	try { ([1] as any).forEach(() => { throw reason; }); } catch (error) { show(error === reason); }
	const inner = () => { try { throw 1; } finally { try { throw 2; } catch (error) { show('inner', error); } } };
	try { inner(); } catch (error) { show('outer', error); }
	try { ([2, 1] as any).sort(() => { throw undefined; }); } catch (error) { show(error); }
}

function reading(anything: any) {
	let text = '';
	for (let i = -1; i <= anything.length; i++) text += `${String(anything[i])},`;
	show(text, anything[0], anything[7], anything.length);
}

function lengths(them: any) {
	for (const it of them) {
		try { show(it?.length, it.length, it.length > 1); } catch (error: any) { show(error.message); }
	}
}

function created() {
	const base: any = { hello() { return `hello ${(this as any).name}`; } };
	const one: any = Object.create(base);
	one.name = 'one';
	show(one.hello(), Object.getPrototypeOf(one) === base, Object.keys(one));
	show(Object.getPrototypeOf(Object.create(null)));
	for (const it of [undefined, 1, 'text'] as any[]) {
		try { Object.create(it); } catch (error: any) { show(error.message); }
	}
}

export function main() {
	mutating();
	receivers();
	results();
	throwing();
	reading(['a', 'b']);
	reading('text');
	reading({ length: 2, '-1': 'before', 0: 'zero' });
	reading(new Uint8Array([1, 2]));
	reading(Object.assign(Object.create({ 1: 'inherited' }), { length: 2 }));
	lengths([[1, 2], 'abc', (a: any, b: any, c: any) => a, { length: 'own' }, { get length() { return 5; } }, {}, 1, new Uint8Array(3), null, undefined]);
	created();
}
