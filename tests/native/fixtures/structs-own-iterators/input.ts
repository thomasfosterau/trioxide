// Classes and objects that write their iterators by hand, which become generators.
const log: string[] = [];

function flush(title: string): void {
    console.log(title, log.splice(0).join(", "));
}

class Stack {
    items: number[] = [];

    [Symbol.iterator](): Iterator<number> {
        let at = this.items.length;
        return {
            next: () => (at > 0 ? { value: this.items[--at], done: false } : { value: undefined, done: true }),
        };
    }
}

class Range implements Iterable<number> {
    constructor(
        readonly from: number,
        readonly to: number,
    ) {}

    [Symbol.iterator](): IterableIterator<number> {
        let at = this.from;
        const to = this.to;
        return {
            next(): IteratorResult<number> {
                log.push(`next ${at}`);
                if (at < to) return { value: at++, done: false };
                return { done: true, value: undefined };
            },
            [Symbol.iterator]() {
                return this;
            },
        };
    }
}

class Skipping {
    constructor(private readonly texts: string[]) {}

    [Symbol.iterator](): Iterator<string> {
        let index = -1;
        return {
            next: () => {
                while (index + 1 < this.texts.length) {
                    index += 1;
                    const text = this.texts[index];
                    if (text === "") continue;
                    if (text === "end") {
                        return { value: undefined, done: true };
                    }
                    return { value: text };
                }
                return { value: undefined, done: true };
            },
        };
    }
}

// What it does with `value` comes before `done`.
class Both {
    [Symbol.iterator](): Iterator<string> {
        let count = 0;
        const value = (): string => {
            log.push(`value ${count}`);
            return `v${count}`;
        };
        const done = (): boolean => {
            log.push(`done ${count}`);
            return ++count > 2;
        };
        return {
            next() {
                return { value: value(), done: done() };
            },
        };
    }
}

class Cursor implements IterableIterator<number> {
    private at = 0;

    constructor(readonly to: number) {}

    next(): IteratorResult<number> {
        if (this.at < this.to) return { value: this.at++, done: false };
        return { value: undefined, done: true };
    }

    [Symbol.iterator](): this {
        return this;
    }
}

class Closing implements IterableIterator<number> {
    next(): IteratorResult<number> {
        return { value: 1, done: false };
    }

    return(): IteratorResult<number> {
        log.push("closed");
        return { value: undefined, done: true };
    }

    [Symbol.iterator](): this {
        return this;
    }
}

class Base implements IterableIterator<number> {
    protected at = 0;

    next(): IteratorResult<number> {
        return this.at < 2 ? { value: this.at++, done: false } : { value: undefined, done: true };
    }

    [Symbol.iterator](): this {
        return this;
    }
}

class Double extends Base {
    override next(): IteratorResult<number> {
        return this.at < 3 ? { value: 2 * this.at++, done: false } : { value: undefined, done: true };
    }
}

class Prices {
    readonly byName = new Map<string, number>([
        ["a", 1],
        ["b", 2],
    ]);
    readonly names = ["x", "y"];
    readonly tags = new Set(["t", "u"]);

    [Symbol.iterator](): MapIterator<[string, number]> {
        return this.byName.entries();
    }
}

class Names {
    private readonly names = ["x", "y"];

    [Symbol.iterator](): Iterator<string> {
        return this.names[Symbol.iterator]();
    }
}

class Tags<T> {
    private readonly tags = new Set<T>();

    add(tag: T): this {
        this.tags.add(tag);
        return this;
    }

    [Symbol.iterator]() {
        return this.tags.values();
    }
}

class List<T> {
    private readonly items: T[] = [];

    add(item: T): this {
        this.items.push(item);
        return this;
    }

    *[Symbol.iterator](): Generator<T> {
        yield* this.items;
    }

    *pairs(): Generator<[T, T]> {
        for (const a of this) for (const b of this) yield [a, b];
    }
}

function steps(): void {
    const stack = new Stack();
    stack.items.push(1, 2, 3);
    for (const it of stack) {
        log.push(String(it));
        // One that goes through it sees what is added.
        if (it === 3) stack.items[0] = 9;
    }
    flush("stack");
    for (const it of new Range(0, 5)) {
        if (it === 1) continue;
        if (it === 3) break;
        log.push(`body ${it}`);
    }
    flush("range");
    console.log([...new Range(2, 5)].join(), Math.max(...new Range(0, 3)));
    const [first, second] = new Range(4, 9);
    console.log(first, second);
    flush("taken");
    console.log([...new Skipping(["a", "", "b", "end", "c"])].join());
    for (const it of new Both()) log.push(it);
    flush("both");
}

function selves(): void {
    const cursor = new Cursor(5);
    for (const it of cursor) if (it === 1) break;
    console.log(cursor.next().value);
    console.log([...cursor].join(), cursor.next().done);
    for (const it of new Closing()) {
        log.push(String(it));
        break;
    }
    flush("closing");
    const all: Base[] = [new Base(), new Double()];
    for (const it of all) console.log([...it].join());
}

function parts(): void {
    const prices = new Prices();
    for (const [name, price] of prices) console.log(name, price);
    console.log(new Map(prices).size);
    for (const name of new Names()) console.log(name);
    const tags = new Tags<string>().add("t").add("u").add("t");
    for (const tag of tags) console.log(tag);
    console.log(Array.from(tags, (it) => it.toUpperCase()).join());
    console.log(new Set(new Tags<number>().add(1).add(2)).size);
    const list = new List<number>().add(1).add(2);
    for (const [a, b] of list.pairs()) console.log(a, b);
    console.log([...list].map((it) => it + 1).join());
}

function objects(from: number): void {
    const evens = {
        from,
        [Symbol.iterator](): Iterator<number> {
            let at = this.from;
            return {
                next: () => {
                    if (at > 6) return { value: undefined, done: true };
                    at += 2;
                    return { value: at - 2, done: false };
                },
            };
        },
    };
    for (const it of evens) console.log(it);
    console.log([...evens].length);
}

function* through(values: unknown): Generator<unknown> {
    log.push("start");
    yield* values as Iterable<unknown>;
    log.push("end");
}

function anything(): void {
    const closing = {
        [Symbol.iterator]() {
            return {
                next: () => ({ value: 1, done: false }),
                return() {
                    log.push("closed");
                    return {};
                },
            };
        },
    };
    for (const it of through(closing)) {
        log.push(String(it));
        break;
    }
    flush("left");
    try {
        for (const it of through(closing)) throw new Error(String(it));
    } catch (error) {
        flush(String(error));
    }
    for (const it of through([1, "a", null])) log.push(String(it));
    flush("mixed");
    console.log([...through("héllo")].join("-"));
    flush("text");
    for (const it of through(new Map([["a", 1]]))) log.push(JSON.stringify(it));
    flush("map");
    try {
        for (const it of through({})) log.push(String(it));
    } catch (error) {
        flush((error as Error).name);
    }
}

export function main(): void {
    steps();
    selves();
    parts();
    objects(2);
    anything();
}
