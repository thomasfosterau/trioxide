import { chunks, map } from "./lists.js";

interface Row {
    id: number;
    name: string;
}

const out: string[] = [];
const say = (...parts: unknown[]) => out.push(parts.join(" "));

function noted<T>(name: string, value: T): T {
    say("evaluated", name);
    return value;
}

function* rows(count: number, prefix = "row"): Generator<Row> {
    say("rows start");
    try {
        for (let id = 0; id < count; id++) yield { id, name: `${prefix} ${id}` };
        say("rows end");
    } finally {
        say("rows closed");
    }
}

function* filter<T>(items: Iterable<T>, test: (item: T) => boolean): Generator<T> {
    say("filter start");
    try {
        for (const item of items) if (test(item)) yield item;
    } finally {
        say("filter closed");
    }
}

function* take<T>(items: Iterable<T>, count: number): Generator<T> {
    if (count <= 0) return;
    for (const item of items) {
        yield item;
        if (--count <= 0) return;
    }
}

function* framed(items: Iterable<Row>): Generator<Row> {
    yield { id: -1, name: "first" };
    yield* items;
    yield { id: -2, name: "last" };
}

function toArray<T>(items: Iterable<T>): T[] {
    const list: T[] = [];
    for (const item of items) list.push(item);
    return list;
}

const total = (items: Iterable<number>) => {
    let sum = 0;
    for (const item of items) sum += item;
    return sum;
};

// Goes through it a second time, when nothing is left.
function twice(items: Iterable<Row>): string {
    let text = "";
    for (const item of items) text += item.id;
    text += "|";
    for (const item of items) text += item.id;
    return text;
}

// The same with one loop.
function repeated(items: Iterable<Row>): string {
    let text = "";
    for (let round = 0; round < 2; round++) {
        text += "|";
        for (const item of items) text += item.id;
    }
    return text;
}

// Goes on with it in each round.
function pairs(items: Iterable<Row>): string {
    const iterator = items[Symbol.iterator]();
    return `${iterator.next().value.id} ${iterator.next().value.id}`;
}

function later(items: Iterable<Row>): () => string {
    return () => {
        let text = "";
        for (const item of items) text += item.name;
        return `${text}.`;
    };
}

// A variable here hides the generator's function.
function hiding(items: Iterable<Row>): string {
    const rows = "hidden";
    let text = rows;
    for (const item of items) text += item.id;
    return text;
}

function reassigned(items: Iterable<Row>, other: Row[]): number {
    if (other.length > 0) items = other;
    let count = 0;
    for (const _ of items) count++;
    return count;
}

function counted(items: Iterable<Row>): number {
    let count = arguments.length;
    for (const _ of items) count++;
    return count;
}

// Each call gives itself another generator.
function* sieve(numbers: Iterable<number>, depth: number): Generator<number> {
    let first = 0;
    if (depth === 0) {
        yield* numbers;
        return;
    }
    for (const it of numbers) {
        if (first === 0) {
            first = it;
            yield it;
        } else if (it % first !== 0) yield it;
    }
}

function* nested(numbers: Iterable<number>, depth: number): Generator<number> {
    if (depth === 0) yield* numbers;
    else yield* nested(map(numbers, (it) => it + 1), depth - 1);
}

function* count(to: number): Generator<number> {
    for (let i = 2; i <= to; i++) yield i;
}

function constants(limit: number): string {
    let size = limit;
    const all = rows(size, noted("prefix", "item"));
    size = 100;
    say("between");
    const odd = filter(all, (it) => it.id % 2 === 1);
    const names = map(odd, (it) => it.name);
    let text = "";
    for (const name of names) text += `${name};`;
    return text;
}

function unused(): void {
    const all = rows(noted("count", 3));
    const some = take(all, 0);
    for (const row of some) say("never", row.name);
}

function inLoop(): string {
    let text = "";
    const all = rows(5);
    for (let round = 0; round < 2; round++) {
        for (const row of take(all, 2)) text += row.id;
        text += "|";
    }
    return text;
}

export function main(): void {
    let sum = 0;
    for (const id of map(filter(rows(6), (it) => it.id % 2 === 0), (it) => it.id)) sum += id;
    say("sum", sum);

    say(total(map(rows(noted("first", 3), noted("second", "x")), noted("third", (it: Row) => it.id))));
    say(toArray(map(framed(rows(2)), (it) => it.name)).join());
    say([...map(rows(3), (it) => it.name)].join(), Array.from(map(rows(2), (it) => it.id)).join());
    say(toArray(chunks(rows(5), 2)).map((it) => it.map((row) => row.id).join("+")).join());

    for (const row of filter(rows(10), (it) => it.id > 2)) {
        say("got", row.name);
        if (row.id === 4) break;
    }
    say(toArray(take(rows(10), 2)).length);
    try {
        for (const row of filter(rows(3), (it) => it.id >= 0)) {
            if (row.id === 1) throw new Error(row.name);
        }
    } catch (error) {
        say("caught", (error as Error).message);
    }
    try {
        toArray(filter(rows(3), (it) => { throw new Error(`test ${it.id}`); }));
    } catch (error) {
        say("caught", (error as Error).message);
    }

    say(twice(rows(3)), repeated(rows(3)), pairs(rows(3)));
    say(later(rows(2))(), hiding(rows(2)), reassigned(rows(2), []), reassigned(rows(2), [{ id: 1, name: "" }]));
    say(counted(rows(2)));
    say(toArray(sieve(sieve(count(20), 1), 1)).join(), toArray(nested(count(4), 3)).join());
    say(constants(4));
    unused();
    say(inLoop());
    console.log(out.join("\n"));
}
