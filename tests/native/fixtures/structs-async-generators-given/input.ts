interface Row {
    id: number;
    name: string;
}

const out: string[] = [];

/// Counts jobs beside the code, so that each line says when it was written.
async function timed(name: string, run: () => Promise<unknown>): Promise<void> {
    let jobs = 0;
    let isDone = false;
    const count = async () => {
        while (!isDone) {
            jobs++;
            await undefined;
        }
    };
    const counting = count();
    log = (text) => out.push(`${name} ${jobs}: ${text}`);
    try {
        log(String(await run()));
    } catch (error) {
        log(`caught ${(error as Error).message}`);
    }
    isDone = true;
    await counting;
}

let log: (text: string) => void = () => {};

async function* rows(count: number): AsyncGenerator<Row> {
    log("start");
    try {
        for (let id = 0; id < count; id++) {
            if (id === 2) await undefined;
            yield { id, name: `row ${id}` };
        }
    } finally {
        log("closed");
    }
}

function* plain(count: number): Generator<Row> {
    for (let id = 0; id < count; id++) yield { id, name: `plain ${id}` };
}

async function* map<T, R>(items: AsyncIterable<T>, change: (item: T) => R | Promise<R>): AsyncGenerator<R> {
    for await (const item of items) yield await change(item);
}

async function* filter<T>(items: AsyncIterable<T>, test: (item: T) => boolean): AsyncGenerator<T> {
    for await (const item of items) if (test(item)) yield item;
}

async function* take<T>(items: AsyncIterable<T>, count: number): AsyncGenerator<T> {
    if (count <= 0) return;
    for await (const item of items) {
        yield item;
        if (--count <= 0) return;
    }
}

async function* batches<T>(items: AsyncIterable<T>, size: number): AsyncGenerator<T[]> {
    let batch: T[] = [];
    for await (const item of items) {
        batch.push(item);
        if (batch.length >= size) {
            yield batch;
            batch = [];
        }
    }
    if (batch.length > 0) yield batch;
}

async function* both(items: AsyncIterable<Row>): AsyncGenerator<Row> {
    yield { id: -1, name: "head" };
    yield* items;
}

async function collect<T>(items: AsyncIterable<T>): Promise<T[]> {
    const list: T[] = [];
    for await (const item of items) list.push(item);
    return list;
}

async function* mixed(items: Iterable<Row> | AsyncIterable<Row>): AsyncGenerator<string> {
    for await (const item of items) yield item.name;
}

export async function main(): Promise<void> {
    await timed("nested", async () => {
        let sum = 0;
        for await (const id of map(filter(rows(6), (it) => it.id % 2 === 0), (it) => it.id)) {
            log(`got ${id}`);
            sum += id;
        }
        return sum;
    });
    await timed("waiting", async () => (await collect(map(rows(3), async (it) => it.name))).join());
    await timed("constants", async () => {
        const all = rows(5);
        const parts = batches(all, 2);
        let text = "";
        for await (const part of parts) text += `${part.map((it) => it.id).join("+")};`;
        return text;
    });
    await timed("left", async () => {
        for await (const row of filter(rows(9), (it) => it.id > 0)) if (row.id === 3) return row.name;
        return "none";
    });
    await timed("taken", async () => (await collect(take(rows(9), 3))).length);
    await timed("none", async () => (await collect(take(rows(9), 0))).length);
    await timed("delegated", async () => (await collect(both(rows(3)))).map((it) => it.name).join());
    await timed("thrown", () => collect(map(rows(3), (it) => { if (it.id === 1) throw new Error(it.name); return it.id; })));
    await timed("rejected", () => collect(map(rows(3), (it) => Promise.reject(new Error(it.name)))));
    await timed("mixed", async () => (await collect(mixed(plain(3)))).join() + (await collect(mixed(rows(2)))).join());
    console.log(out.join("\n"));
}
