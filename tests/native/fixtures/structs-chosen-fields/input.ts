// Properties of objects that a variable with a few possible values names.

type Side = "left" | "right";

class Branch<T> {
    left: Branch<T> | null = null;
    right: Branch<T> | null = null;
    constructor(readonly value: T) {}
}

class Tree<T> {
    private root: Branch<T> | null = null;
    size = 0;
    constructor(private readonly compare: (a: T, b: T) => number) {}
    insert(value: T): boolean {
        if (!this.root) {
            this.root = new Branch(value);
            this.size++;
            return true;
        }
        let at = this.root;
        for (;;) {
            const order = this.compare(value, at.value);
            if (order === 0) return false;
            const side = order < 0 ? "left" : "right";
            const next = at[side];
            if (!next) {
                at[side] = new Branch(value);
                this.size++;
                return true;
            }
            at = next;
        }
    }
    edge(side: Side): T | undefined {
        let at = this.root;
        while (at?.[side]) at = at[side];
        return at?.value;
    }
    values(): T[] {
        const out: T[] = [];
        const go = (it: Branch<T> | null) => {
            if (!it) return;
            go(it.left);
            out.push(it.value);
            go(it.right);
        };
        go(this.root);
        return out;
    }
}

type Level = "debug" | "info" | "warn-ing";

interface Counts {
    debug: number;
    info: number;
    "warn-ing": number;
}

const LABELS: Record<Level, string> = { debug: "D", info: "I", "warn-ing": "W" };

function tally(levels: Level[]): Counts {
    const counts: Counts = { debug: 0, info: 0, "warn-ing": 0 };
    for (const level of levels) {
        counts[level]++
        counts[level] += LABELS[level].length
        ++counts[level]
    }
    return counts;
}

interface Point {
    x: number;
    y: number;
}

function moved(point: Point, axis: keyof Point, by: number): Point {
    const next = { ...point };
    const other = axis === "x" ? "y" : "x";
    next[axis] = point[axis] + by * (next[other] = point[other] + 1);
    return next;
}

type Shape = { kind: "circle"; radius: number } | { kind: "square"; side: number };

class Areas {
    calls = 0;
    circle(shape: { radius: number }): number {
        this.calls++;
        return Math.round(shape.radius * shape.radius * Math.PI);
    }
    square(shape: { side: number }): number {
        this.calls++;
        return shape.side * shape.side;
    }
    of(shape: Shape): number {
        return this[shape.kind](shape as never);
    }
}

// Without a variable for the key.
function between(point: Point, by: number): string {
    const seen: number[] = [];
    for (let i = 0; i < 4; i++) {
        point[i % 2 ? "x" : "y"] += by;
        seen.push(point[i > 1 ? "x" : "y"], point[point.x > 2 ? "x" : "y"]);
    }
    return seen.join();
}

// A key that changes while it is used, and one with a getter, which has to run once each time.
function changing(): string {
    const point: Point = { x: 1, y: 2 };
    let axis: keyof Point = "x" as keyof Point;
    const flip = () => {
        axis = axis === "x" ? "y" : "x";
        return 10;
    };
    point[axis] = flip();
    point[axis] += flip();
    return JSON.stringify([point, axis]);
}

class Turn {
    reads = 0;
    get axis(): keyof Point {
        return this.reads++ % 2 === 0 ? "x" : "y";
    }
}

function turning(): string {
    const turn = new Turn();
    const point: Point = { x: 1, y: 2 };
    const read = [point[turn.axis], point[turn.axis], point[turn.axis]];
    return JSON.stringify([read, turn.reads]);
}

interface Settings {
    width?: number;
    title: string;
    open: boolean;
}

function set<K extends keyof Settings>(settings: Settings, key: K, value: Settings[K]): Settings[K] {
    const before = settings[key];
    settings[key] = value;
    return before;
}

function totals(words: Record<string, number>, names: string[]): number {
    let sum = 0;
    for (const name of names) sum += words[name] ?? 0;
    const first: "a" | "b" = names.length > 2 ? "a" : "b";
    return sum * 10 + (words[first] ?? -1);
}

interface Handlers {
    open?: (name: string) => string;
    close: (name: string) => string;
}

function handle(handlers: Handlers, event: keyof Handlers): string {
    return handlers[event]?.("door") ?? "nothing";
}

export function main(): void {
    const tree = new Tree<number>((a, b) => a - b);
    for (let i = 0; i < 20; i++) tree.insert((i * 7) % 11);
    console.log(tree.size, tree.edge("left"), tree.edge("right"), tree.values().join());
    const words = new Tree<string>((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    for (const word of "the quick brown fox jumps over the lazy dog".split(" ")) words.insert(word);
    console.log(words.size, words.edge("left"), words.edge("right"), words.values());
    console.log(tally(["info", "warn-ing", "info", "debug", "info"]));
    console.log(moved({ x: 1, y: 2 }, "x", 3), moved({ x: 1, y: 2 }, "y", 3));
    const areas = new Areas();
    const shapes: Shape[] = [{ kind: "circle", radius: 2 }, { kind: "square", side: 3 }];
    console.log(shapes.map((it) => areas.of(it)), areas.calls);
    console.log(changing(), turning(), between({ x: 1, y: 2 }, 2));
    const settings: Settings = { title: "a", open: false };
    console.log(set(settings, "width", 3), set(settings, "title", "b"), set(settings, "open", true));
    console.log(settings, set(settings, "width", undefined), settings);
    console.log(totals({ a: 1, b: 2 }, ["a", "b", "c"]), totals({ c: 1 }, ["c"]));
    const handlers: Handlers = { close: (name) => `${name} closed` };
    console.log(handle(handlers, "open"), handle(handlers, "close"));
    handlers.open = (name) => `${name} opened`;
    console.log(handle(handlers, "open"));
}
