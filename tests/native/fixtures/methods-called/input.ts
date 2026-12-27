// Methods found and called in one step, and variables that a function gives away as it returns.

const log: unknown[] = [];

function attempt(run: () => unknown): unknown {
	try {
		return run();
	} catch (error) {
		return `${(error as Error).name}: ${(error as Error).message}`;
	}
}

const Shape: any = function (this: any, name: string) {
	this.name = name;
};
Shape.prototype.describe = function (this: any, ...more: unknown[]) {
	return `${this.name}(${more.join()})`;
};
Shape.prototype.replaceItself = function (this: any, by: unknown) {
	Shape.prototype.replaceItself = () => `replaced by ${by}`;
	this.replaceItself = undefined;
	delete this.replaceItself;
	return "itself";
};

function describe(value: any, one: unknown) {
	return value.describe(one, 2);
}

function kinds() {
	const own: any = new Shape("own");
	own.describe = function (this: any, x: unknown) {
		return `own ${this.name} ${x}`;
	};
	const getter = {
		name: "getter",
		get describe() {
			log.push("got");
			return (x: unknown) => `from a getter ${x}`;
		},
	};
	const below = Object.create(new Shape("above"));
	const proxy = new Proxy(new Shape("target"), {
		get(target, key, receiver) {
			log.push(`get ${String(key)}`);
			return Reflect.get(target, key, receiver);
		},
	});
	const typed: any = new Uint8Array(2);
	typed.describe = (x: unknown) => `typed ${x}`;
	const callable: any = () => 1;
	callable.describe = (x: unknown) => `callable ${x}`;
	return [new Shape("plain"), own, getter, below, proxy, typed, callable, { describe: 1 }, {}, null, undefined, 5, "text"];
}

function changes(shape: any) {
	const seen: unknown[] = [];
	const original = Shape.prototype.describe;
	for (let i = 0; i < 12; i++) {
		if (i === 4) {
			Shape.prototype.describe = () => "another";
		}
		if (i === 6) {
			shape.describe = () => "its own";
		}
		if (i === 8) {
			delete shape.describe;
			delete Shape.prototype.describe;
		}
		if (i === 10) {
			Shape.prototype.describe = original;
		}
		seen.push(attempt(() => describe(shape, i)));
	}
	return seen;
}

// An argument that changes which method it is comes too late.
function argumentThatChanges() {
	const object: any = { method: (x: unknown) => `first ${x}` };
	return object.method((object.method = (x: unknown) => `second ${typeof x}`) && 1);
}

// So does a getter that changes an argument, which is read after it.
let outside: any = "before";
function getterThatChanges() {
	let inside: any = "before";
	const object: any = {
		get method() {
			outside = "after";
			inside = "after";
			return (...all: unknown[]) => all.join();
		},
	};
	return [
		object.method(outside),
		object.method(inside),
		object.method(`${inside}`, [inside], outside),
	];
}

function resetFirst() {
	let inside: any = 1;
	const object: any = {
		get method() {
			inside++;
			return (x: any) => (typeof x === "function" ? x() : x);
		},
	};
	return [object.method([inside]), object.method({ inside }), object.method(-inside), object.method(() => inside)];
}

function order(object: any) {
	return [
		attempt(() => object.missing((() => log.push("evaluated"))())),
		attempt(() => object.missing(log)),
		attempt(() => object.nothing.missing(log)),
	];
}

function given(value: any, again: boolean): any {
	let held = [value];
	const other = held;
	held.push(again);
	if (again) {
		return held;
	}
	held = [other.length];
	return again || (value ? held : other);
}

function kept(value: any): any {
	const inside = [value];
	const read = () => inside;
	log.push(read().length);
	return inside;
}

function finallyChanged(value: any): any {
	let result = [value];
	try {
		return result;
	} finally {
		result.push("in finally");
		result = [];
	}
}

function closes(list: any): any {
	for (const item of list) {
		const found = { item };
		if (item === 2) {
			return found;
		}
	}
	return list;
}

function* counted() {
	try {
		yield 1;
		yield 2;
		yield 3;
	} finally {
		log.push("closed");
	}
}

export function main() {
	const all = kinds();
	const described: unknown[] = [];
	for (let i = 0; i < 4; i++) {
		for (const value of all) {
			described.push(attempt(() => describe(value, i)));
		}
	}
	const itself = new Shape("itself");
	return {
		described,
		changed: changes(new Shape("changed")),
		itself: [itself.replaceItself(1), itself.replaceItself(2)],
		argument: argumentThatChanges(),
		getter: getterThatChanges(),
		reset: resetFirst(),
		order: order({}),
		given: [given(1, true), given(1, false), given(0, false)],
		kept: kept("x"),
		finally: finallyChanged("y"),
		closed: [closes(counted()), closes([1])],
		log,
	};
}
