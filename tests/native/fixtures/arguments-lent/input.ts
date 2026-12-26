// Functions get arguments where the caller keeps them, and parameters are references to them.
// Each still has to be the value that it was when the call began.
const lines: string[] = [];
const say = (...values: unknown[]) => lines.push(values.map(String).join(' '));
const any = (value: unknown): any => value;
const make = (name: string): any => ({ name, tags: [name + '!'] });
// Unknown to the compiler, so that calls go through function values.
const functions: any = { ...{} };

function reassigning(): void {
	let shared: any = make('first');
	functions.replace = (a: any, b: any) => {
		shared = make('second');
		churn();
		return `${a.name} ${b.name} ${shared.name}`;
	};
	say(functions.replace(shared, shared));
	let own: any = make('own');
	const other = make('other');
	functions.join = (a: any, b: any, c: any) => `${a.name}-${b.name}-${c?.name}`;
	say(functions.join(own, (own = make('new')), own), functions.join(other, (own = other), own));
	const box = any({ held: make('held') });
	functions.empty = (held: any, _other: any) => {
		box.held = undefined;
		churn();
		return held.tags[0];
	};
	say(functions.empty(box.held, other), box.held);
	let list: any[] | undefined = [make('in list'), other];
	functions.clear = (item: any, from: any) => {
		from.length = 0;
		list = undefined;
		churn();
		return item.name + from.length;
	};
	const [item] = list;
	say(functions.clear(item, list), list);
}

function churn(): void {
	const loops = [];
	for (let i = 0; i < 50; i++) {
		const node: any = { i };
		node.self = node;
		loops.push(node);
	}
}

function closures(): void {
	functions.later = (a: any, b: any) => () => a.name + b.name;
	const kept = [functions.later(make('x'), make('y')), functions.later(make('z'), any({ name: 1 }))];
	churn();
	say(kept.map((it: any) => it()).join());
	functions.nested = (a: any, b: any) => [1, 2].map((n) => ((c: any) => () => c.name + b.name + n)(a)).map((it) => it()).join();
	say(functions.nested(make('p'), make('q')));
	functions.pattern = ({ name, tags: [tag] }: any, rest: any, ...more: any[]) => `${name} ${tag} ${rest.name} ${more.length}`;
	say(functions.pattern(make('m'), make('n'), 1, 2), functions.pattern(make('m'), make('n')));
	functions.few = (a: any, b: any, c = b) => [a, b, c].join('|');
	say(functions.few(1), functions.few(1, 2), functions.few(1, 2, 3, 4), functions.few.length);
}

class Receiver {
	name = 'receiver';
	pass(run: any): string {
		return run(this, this.name, 5);
	}
}

async function suspended(): Promise<void> {
	functions.wait = async (a: any, b: any) => {
		await null;
		churn();
		await null;
		return a.name + b.name;
	};
	functions.walk = function* (a: any, b: any) {
		yield a.name;
		churn();
		yield b.name;
	};
	const later = functions.wait(make('async '), make('arguments'));
	const walk = functions.walk(make('yielded'), make('too'));
	churn();
	say(await later, [...walk].join());
	functions.awaiting = (a: any, b: any, c: any) => `${a.name}${b}${c.name}`;
	let own = make('kept');
	say(functions.awaiting(own, await functions.wait(own, own), own));
	say(functions.awaiting(own, await (async () => ((own = make('changed')), 1))(), own));
}

function conditions(): void {
	const log: string[] = [];
	const at = (name: string, value: unknown): any => (log.push(name), value);
	const pick = (a: any, b: any, c: any): string => {
		if (at('a', a) || (at('b', b) && at('c', c))) return 'yes';
		return !(at('a', a) || at('b', b)) ? 'neither' : 'no';
	};
	const values = [0, '', null, undefined, NaN, 'x', {}, 0n];
	say(values.map((a, i) => pick(a, values[(i * 3) % 8], values[(i * 5) % 8])).join(), log.join(''));
	const value = (a: any, b: any) => [a || b, a && b, a ?? b, !(a && b), !!(a || b), (a && b) ? 1 : 2].map(String).join();
	say(value(0, 'b'), value('a', ''), value(null, undefined));
	let count = 0;
	while (at('w', count < 3) && (any(count) === 1 ? any(true) : any('go'))) count++;
	say(count, log.length);
	const missing = any({});
	try {
		if (missing.a || missing.b.c) say('never');
	} catch (error) {
		say((error as Error).message);
	}
}

export async function main(): Promise<void> {
	reassigning();
	closures();
	say(new Receiver().pass((self: any, name: string, n: number) => self.name === name && n));
	await suspended();
	conditions();
	console.log(lines.join('\n'));
}
