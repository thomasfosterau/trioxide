// Methods of iterators, which become loops where the types say what they go through.
class User {
    constructor(
        readonly name: string,
        readonly age: number,
        readonly active: boolean,
        readonly tags: string[] = [],
    ) {}
}

const users = new Map<string, User>([
    ["ada", new User("Ada", 36, true, ["a", "b"])],
    ["bob", new User("Bob", 17, false)],
    ["cy", new User("Cy", 52, true, ["c"])],
    ["di", new User("Di", 41, false, ["d", "e"])],
    ["ed", new User("Ed", 29, true)],
]);

const log: string[] = [];

function* noisy(to: number): Generator<number> {
    try {
        for (let i = 0; i < to; i++) {
            log.push(`make ${i}`);
            yield i;
        }
        log.push("done");
    } finally {
        log.push("closed");
    }
}

function flush(title: string): void {
    console.log(title, log.splice(0).join(", "));
}

function loops(): void {
    let total = 0;
    for (const age of users.values().filter((it) => it.active).map((it) => it.age)) total += age;
    console.log(total);
    for (const [key, { name: who, tags }] of users.entries().filter(([, { tags }]) => tags.length > 0)) {
        console.log(key, who, tags.length);
    }
    for (const { name, index } of users.values().map(({ name }, index) => ({ name, index }))) {
        console.log(index, name);
    }
    // The index is that of what gets to the function.
    for (const text of users.keys().filter((_, i) => i % 2 === 0).map((it, i) => `${i}${it}`)) console.log(text);
    outer: for (const a of users.values().map((it) => it.name)) {
        for (const b of users.values().map((it) => it.name)) {
            if (b === "Cy") continue outer;
            if (a === "Di") break outer;
            console.log(a, b);
        }
    }
    let last = "";
    for (last of users.keys().map((it) => it.toUpperCase()));
    console.log(last);
    for (const a of noisy(2).map((it) => it + 1)) for (const b of noisy(a).map((it) => it * 10)) log.push(`${a} ${b}`);
    flush("nested");
}

function order(): void {
    const seen = noisy(4)
        .filter((it) => {
            log.push(`filter ${it}`);
            return it !== 1;
        })
        .map((it) => {
            log.push(`map ${it}`);
            return it * 2;
        });
    for (const it of seen) log.push(`body ${it}`);
    flush("kept");
    for (const it of noisy(4)
        .filter((it) => {
            log.push(`filter ${it}`);
            return it !== 1;
        })
        .map((it) => {
            log.push(`map ${it}`);
            return it * 2;
        })) {
        if (it === 0) continue;
        log.push(`body ${it}`);
        break;
    }
    flush("loop");
    try {
        noisy(3).map((it) => fail(it)).toArray();
    } catch (error) {
        log.push(String(error));
    }
    flush("thrown");
}

function fail(it: number): number {
    if (it === 1) throw new Error("no");
    return it;
}

function limits(count: number): void {
    for (const it of noisy(5).take(2)) log.push(`body ${it}`);
    flush("take");
    for (const it of noisy(9).drop(1).take(4).filter((it) => it % 2 === 0)) {
        if (it === 2) continue;
        log.push(`body ${it}`);
    }
    flush("continue");
    for (const it of noisy(9).take(4).drop(2).take(1).map((it) => -it)) log.push(`body ${it}`);
    flush("twice");
    for (const it of noisy(9).take(count)) {
        for (const other of [1, 2, 3]) {
            if (other === 2) continue;
            log.push(`${it} ${other}`);
        }
    }
    flush(`take ${count}`);
    console.log(noisy(9).drop(count).toArray().length);
    flush(`drop ${count}`);
}

function ends(): void {
    const names: string[] = users.values().map((it) => it.name).toArray();
    console.log(names.join());
    console.log([...users.values().map((it) => it.age)].reduce((a, b) => a + b, 0));
    console.log([0, ...users.values().map((it) => it.age), 1].length);
    console.log(Math.max(...users.values().map((it) => it.age)));
    console.log(users.values().map((it) => it.age).reduce((sum, it, i) => sum + it * i, 0));
    console.log(users.values().map((it) => it.age).reduce((most, it) => (it > most ? it : most)));
    console.log(users.values().reduce((all: string[], it) => [...all, ...it.tags], []).join());
    const byAge = users.values().reduce((all, it) => all.set(it.age, it), new Map<number, User>());
    console.log(byAge.get(52)?.name);
    console.log(users.values().some((it) => it.age > 50), users.values().some((it) => it.age > 60));
    console.log(users.values().every((it) => it.age > 10), users.values().every((it) => it.active));
    console.log(users.values().find((it) => it.age < 30)?.name, users.values().find((it) => it.age < 3));
    users.values().filter((it) => it.active).forEach((it, i) => log.push(`${i}${it.name}`));
    flush("each");
    console.log(Array.from(users.values(), (it) => it.age + 1).join());
    console.log(Array.from(users, ([key, { age }], i) => `${key}${age}${i}`).join());
    console.log(Array.from(new Set([3, 1, 3]), (it) => it * 2).join());
    console.log(Array.from(users.keys().filter((it) => it.length === 2)).join());
    console.log(new Set(users.values().map((it) => it.active)).size);
    const lengths = new Map(users.entries().map(([key, it]): [string, number] => [key, it.tags.length]));
    console.log(lengths.get("ada"));
    console.log(JSON.stringify(Object.fromEntries(users.entries().map(([key, { age }]) => [key, age] as const))));
    console.log(noisy(3).find((it) => it === 1));
    flush("found");
    try {
        noisy(0).reduce((a, b) => a + b);
    } catch (error) {
        console.log(String(error));
    }
    flush("empty");
}

function entries(): void {
    for (const it of users.entries().filter(([key]) => key !== "bob").take(2)) console.log(it.length, it[0], it[1].name);
    for (const [, { name }] of users.entries().drop(3)) console.log(name);
    for (const [key = "none", user] of users.entries().take(1)) console.log(key, user.name);
    const pairs = users.entries().filter(([, it]) => it.active).map((it) => it).toArray();
    console.log(pairs.length, pairs[0][0], pairs[0][1].age);
    console.log(users.entries().map((it, i) => `${it[0]}${i}`).toArray().join());
    console.log(users.entries().find(([, it]) => it.age === 41)?.[0]);
    console.log(users.entries().reduce((sum, [key, it]) => sum + key.length * it.age, 0));
    console.log(users.entries().map(([key, it]) => key.length + it.age).reduce((a, b) => a + b));
    console.log(users.entries().reduce((a, b) => (a[1].age > b[1].age ? a : b))[0]);
    const letters = ["x", "y", "z"];
    for (const [i, letter] of letters.entries().filter(([i]) => i > 0)) console.log(i, letter);
    console.log(letters.values().map((it) => it + it).toArray().join(), letters.length);
    // The keys and values of what the loop's functions keep are those of its own step.
    const kept = users.entries().map(([key, it]) => () => key + it.age).toArray();
    console.log(kept.map((it) => it()).join());
}

type Shape = { kind: "circle"; radius: number } | { kind: "square"; side: number };
const isCircle = (it: Shape): it is Extract<Shape, { kind: "circle" }> => it.kind === "circle";

function narrowed(shapes: Set<Shape>): void {
    for (const { radius } of shapes.values().filter(isCircle)) console.log(radius);
    console.log(shapes.values().filter((it) => it.kind === "square").map((it) => it.side).toArray().join());
    console.log(shapes.values().filter((it): it is Extract<Shape, { kind: "square" }> => it.kind === "square").map((it) => it.side * 2).toArray().join());
}

function captured(): void {
    const calls: (() => string)[] = [];
    for (const it of users.keys().map((it) => () => it)) calls.push(it);
    for (let it of users.keys().map((it) => `${it}!`)) {
        calls.push(() => it);
        it += "?";
    }
    console.log(calls.map((it) => it()).join());
    // One in a function of another.
    const tags = users.values().map((user) => user.tags.values().map((it) => user.name + it).toArray().join("+"));
    console.log([...tags].join());
    console.log(users.values().map((user) => user.tags.values().map((it) => user.name + it).toArray().join("+")).toArray().join());
    // Functions that see what is there when they are called.
    const later = users.values().map((it) => it.age).reduce((all, it) => () => all() + it, () => 0);
    console.log(later());
}

class Shop {
    private readonly rate = 2;
    private readonly items = new Map<string, number>([["a", 1], ["b", 2]]);

    *priced(): Generator<number> {
        yield* this.items.values();
    }

    total(): number {
        return this.priced().map((it) => it * this.rate).reduce((a, b) => a + b, 0);
    }
}

// Those of a program's own have methods of their own, and those of arrays go by steps.
class Own {
    values(): number[] {
        return [1, 2, 3];
    }
}

function others(): void {
    console.log(new Own().values().filter((it) => (log.push(`f${it}`), it > 1)).map((it) => (log.push(`m${it}`), it)).length);
    flush("array");
    const it = users.values();
    for (const user of it.take(2)) console.log(user.name);
    console.log(it.next().value?.name);
    for (const bad of [-1, NaN]) {
        try {
            console.log(users.values().take(bad).toArray().length);
        } catch (error) {
            console.log(String(error));
        }
    }
    for (const match of "a1b22".matchAll(/\d+/g).map((it) => it[0].length)) console.log(match);
    const count = users
        .keys()
        .toArray().length;
    console.log(count);
}

function patterns(): void {
    const [first, , third] = users.values();
    console.log(first.name, third.age);
    const [oldest, ...rest] = users.values().map((it) => it.age);
    console.log(oldest, rest.join());
    const [[key, { name }]] = users;
    console.log(key, name);
    const [one = 7, two = 8] = noisy(1);
    console.log(one, two);
    flush("ended");
    const [zero] = noisy(4);
    console.log(zero);
    flush("left");
    const [none] = new Set<string>();
    console.log(none);
}

async function waits(): Promise<void> {
    for (const it of users.keys().map((it) => it.length).take(2)) console.log(await Promise.resolve(it));
    console.log((await Promise.all(users.keys().map(async (it) => it.length))).join());
}

export async function main(): Promise<void> {
    loops();
    order();
    limits(2);
    limits(0);
    limits(2.5);
    ends();
    entries();
    narrowed(new Set<Shape>([{ kind: "circle", radius: 1 }, { kind: "square", side: 2 }]));
    captured();
    console.log(new Shop().total());
    others();
    patterns();
    await waits();
}
