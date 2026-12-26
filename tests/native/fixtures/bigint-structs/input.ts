// BigInts in objects, between functions, and where some code needs them as any other value.

interface Point {
    x: bigint;
    y: bigint;
    name: string;
}

function point(x: bigint, y: bigint): Point {
    return { x, y, name: `${x},${y}` };
}

function manhattan(a: Point, b: Point): bigint {
    const [dx, dy] = [a.x - b.x, a.y - b.y];
    return (dx < 0n ? -dx : dx) + (dy < 0n ? -dy : dy);
}

abstract class Shape {
    constructor(protected readonly scale: bigint) {}
    abstract area(): bigint;
    get scaled(): bigint {
        return this.area() * this.scale;
    }
}

class Square extends Shape {
    constructor(private side: bigint) {
        super(3n);
    }
    area() {
        return this.side ** 2n;
    }
}

class Unit extends Shape {
    constructor() {
        super(5n);
    }
    area() {
        return 1n;
    }
}

class Random {
    #state: bigint;
    calls = 0;
    constructor(seed: bigint) {
        this.#state = BigInt.asUintN(64, seed);
    }
    next(): bigint {
        this.calls++;
        this.#state = BigInt.asUintN(64, this.#state * 6364136223846793005n + 1n);
        return this.#state >> 32n;
    }
    static range(random: Random, end: bigint) {
        return random.next() % end;
    }
}

class Account {
    static opened = 0n;
    balance = 0n;
    limit: bigint | undefined;
    history: bigint[] = [];
    deposit(cents: bigint): this {
        this.balance += cents;
        this.history.push(cents);
        return this;
    }
    withdraw(cents: bigint) {
        if (this.limit !== undefined && cents > this.limit) throw new RangeError(`over ${this.limit}`);
        this.balance -= cents;
        this.history.push(-cents);
    }
}

async function later(value: bigint): Promise<bigint> {
    await null;
    return value * 2n;
}

function* halves(value: bigint) {
    while (value > 0n) {
        yield value;
        value /= 2n;
    }
}

function withDefault(value = 7n, times?: bigint) {
    return times === undefined ? value : value * times;
}

function name(value: bigint) {
    switch (value) {
        case 0n:
            return 'none';
        case 1n:
            return 'one';
        default:
            return value > 10n ? 'many' : 'some';
    }
}

function attempt(run: () => unknown) {
    try {
        return String(run());
    } catch (error) {
        return String(error);
    }
}

function sumOf(values: Iterable<bigint>) {
    let total = 0n;
    for (const value of values) total += value;
    return total;
}

function hoisted(count: bigint) {
    for (var i = 0n; i < count; i++) {
        var last = i * 3n;
    }
    return `${i} ${last!}`;
}

function nested(start: bigint) {
    let counter = start;
    const step = () => ++counter;
    const back = () => counter--;
    step();
    step();
    back();
    const holder = { value: counter, step };
    holder.value++;
    holder.step();
    return [counter, holder.value, holder.value++ + ++holder.value].join(' ');
}

export async function main(): Promise<string> {
    const lines: unknown[] = [];
    const a = point(1n, -5n);
    const b = point(2n ** 40n, 9n);
    lines.push(manhattan(a, b), a.name, a.x === 1n, a.x + b.y, JSON.stringify(Object.keys(a)));
    a.x += b.x;
    b.y--;
    lines.push(a.x, b.y, attempt(() => JSON.stringify(a)));
    const { x, y: other } = b;
    lines.push(x * other, { ...a, x: 4n }.x);
    const shapes: Shape[] = [new Square(12n), new Unit(), new Square(1n << 40n)];
    lines.push(shapes.map((it) => it.area()).join(), shapes.map((it) => it.scaled).join());
    const random = new Random(2n ** 70n + 99n);
    for (let i = 0; i < 4; i++) lines.push(random.next(), Random.range(random, 6n));
    lines.push(random.calls);
    const account = new Account().deposit(1050n).deposit(250n);
    account.withdraw(300n);
    account.limit = 100n;
    Account.opened++;
    lines.push(account.balance, account.history.join(), attempt(() => account.withdraw(101n)), Account.opened);
    lines.push(await later(21n), (await Promise.all([later(1n), later(2n)])).join());
    lines.push([...halves(100n)].join(), sumOf(halves(9n)), sumOf(new Set([4n, 5n])), withDefault(), withDefault(3n), withDefault(3n, 4n));
    lines.push([0n, 1n, 5n, 50n].map(name).join(), hoisted(4n), nested(10n));
    const list = [5n, 3n, 9n, 1n];
    lines.push(list.reduce((x, y) => x * y + 1n, 1n), list.toSorted((x, y) => (x < y ? -1 : x > y ? 1 : 0)).join());
    lines.push(list.indexOf(9n), list.includes(1n), Math.max(...list.map(Number)), list.map((it) => it & 1n).join(''));
    const counts = new Map<bigint, bigint>();
    for (const it of [1n, 2n, 1n]) counts.set(it, (counts.get(it) ?? 0n) + 1n);
    lines.push([...counts].join(';'), [1, 2, 3].map(BigInt).join(), new BigInt64Array([1n, -1n]).join());
    lines.push((5n).toString(2), (255n).toString(16), (1234567n).toLocaleString('en-US'), Object(5n) + 1n, typeof a.x);
    const either: bigint | string = random.calls > 100 ? 'text' : 8n;
    lines.push(typeof either, either || 'empty', 0n || 'zero', 0n && 'not', a.x ? 'yes' : 'no', (0n as bigint | null) ?? 3n);
    let maybe: bigint | undefined;
    lines.push(maybe, (maybe ??= 6n), (maybe &&= maybe + 1n), maybe);
    return lines.map(String).join('\n');
}
