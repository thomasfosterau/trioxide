// Short strings that a function only looks at, except for giving them to one that keeps them.

const kept: unknown[] = [];
const byName: Record<string, unknown> = {};

const keepers: Record<string, (...values: any[]) => void> = {
    list: (value) => kept.push(value),
    field: (name, value) => {
        byName[name] = value;
    },
    object: (value) => kept.push({ value }),
};

function start(way: string, secure: boolean, id: number): number {
    const protocol = `${secure ? "https" : "http"}`;
    const name = `${id}-${way}`;
    let length = protocol.length + name.length;
    if (id % 2 === 0) {
        if (way === "field") keepers[way]!(name, protocol);
        else keepers[way]!(name);
    }
    length += `${protocol}://${name}`.length;
    return length;
}

async function wait(way: string, id: number): Promise<number> {
    const name = `${id}+${way}`;
    await null;
    if (id % 2 === 0) keepers[way]!(name, id);
    await null;
    return name.length;
}

export async function main(): Promise<void> {
    let sum = 0;
    for (let i = 0; i < 12; i++) {
        for (const way of ["list", "field", "object"]) sum += start(way, i % 4 === 0, i);
    }
    const waits: Promise<number>[] = [];
    for (let i = 0; i < 6; i++) for (const way of ["list", "field", "object"]) waits.push(wait(way, i));
    for (const it of waits) sum += await it;
    console.log(sum, JSON.stringify(kept));
    console.log(JSON.stringify(byName));
}
