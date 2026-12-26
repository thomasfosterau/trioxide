// Methods of object literals are properties like others, unless they use `super`.
const lines: string[] = [];
const say = (...values: unknown[]) => lines.push(values.map(String).join(' '));
const any = (value: unknown): any => value;

const describe = (object: any): string =>
	Reflect.ownKeys(object)
		.map((key) => {
			const found = Object.getOwnPropertyDescriptor(object, key)!;
			const flags = [found.writable, found.enumerable, found.configurable].map((it) => (it ? 1 : 0)).join('');
			return `${String(key)}:${flags}:${typeof found.value === 'function' ? `${found.value.name}/${found.value.length}` : String(found.value)}`;
		})
		.join(' ');

function counter(start: number): any {
	const self = any({
		value: start,
		get() {
			return self.value;
		},
		add(n: number) {
			self.value += n;
			return this === self;
		},
	});
	return self;
}

const log: string[] = [];
const noted = (name: string): string => (log.push(name), name);

function keys(): void {
	const symbol = Symbol('sym');
	const object = any({
		b() {},
		2(_a: unknown) {},
		a: 1,
		'with space'(_a: unknown, _b: unknown) {},
		1: 'one',
		__proto__() {
			return 'own';
		},
		[noted('computed')](_a: unknown) {},
		[symbol]() {},
		last: noted('last'),
		async *gen() {},
	});
	say(describe(object), log.join());
	say(object.__proto__(), Object.getPrototypeOf(object) === Object.prototype);
	const twice = any({
		same() {
			return 1;
		},
		other: 2,
		...{ spread: 3 },
		['same']() {
			return 4;
		},
	});
	say(describe(twice), twice.same());
	const doubled = any({ x: 1, ['x']() {}, get y() { return this.x.name; }, y2() {}, set y(_v: unknown) {} });
	say(describe(doubled), doubled.y);
	say('prototype' in object.b, Object.hasOwn(object.b, 'prototype'));
	try {
		new object.b();
	} catch (error) {
		say((error as Error).name);
	}
}

function supers(): void {
	const parent = {
		name: 'parent',
		hello() {
			return `hello ${any(this).name}`;
		},
	};
	const child = {
		__proto__: parent,
		name: 'child',
		hello() {
			return `${any(super.hello)()} / ${super.hello()}`;
		},
		inArrow() {
			return [1].map(() => super.hello())[0];
		},
		inDefault(text = (() => super.hello())()) {
			return text;
		},
		nested() {
			const inner = {
				__proto__: { hello: () => 'inner parent' },
				hello() {
					return super.hello();
				},
			};
			return inner.hello();
		},
		plain() {
			return this.name;
		},
	};
	say(child.inArrow(), child.inDefault(), child.nested(), child.plain());
	const plain = { toString() { return `[${super.toString()}]`; }, other() { return 1; } };
	say(plain, plain.other());
	try {
		say(child.hello());
	} catch (error) {
		say((error as Error).name);
	}
}

export async function main(): Promise<void> {
	const counters = Array.from({ length: 3 }, (_, i) => counter(i));
	say(counters.map((it) => it.add(2)).join(), counters.map((it) => it.get()).join());
	say(counters[0].get === counters[1].get, describe(counters[2]));
	keys();
	supers();
	const later = any({ async wait(n: number) { return n + this.extra; }, *[Symbol.iterator]() { yield* [1, 2]; }, extra: 1 });
	say(await later.wait(2), [...later].join());
	console.log(lines.join('\n'));
}
