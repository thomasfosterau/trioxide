// Loops through something or else an empty array, and arrays of indexes.

class Graph {
    edges = new Map<string, Set<string>>();

    connect(from: string, to: string) {
        if (!this.edges.has(from)) this.edges.set(from, new Set());
        this.edges.get(from)!.add(to);
        return this;
    }

    order(): string[] {
        const incoming = new Map<string, number>();
        for (const [from, all] of this.edges) {
            incoming.set(from, incoming.get(from) ?? 0);
            for (const to of all) incoming.set(to, (incoming.get(to) ?? 0) + 1);
        }
        const ready = [...incoming].filter(([, count]) => count === 0).map(([name]) => name);
        const order: string[] = [];
        while (ready.length > 0) {
            const name = ready.shift()!;
            order.push(name);
            for (const to of this.edges.get(name) ?? []) {
                const left = incoming.get(to)! - 1;
                incoming.set(to, left);
                if (left === 0) ready.push(to);
            }
        }
        return order;
    }
}

let asked = 0;
function numbers(name: string): number[] | null {
    asked++;
    return name === "none" ? null : [name.length, asked];
}

function* some(name: string): Generator<string> {
    for (const n of numbers(name) ?? []) yield `${name}${n}`;
}

export function main() {
    const graph = new Graph().connect("a", "b").connect("a", "c").connect("b", "d").connect("c", "d");
    console.log(graph.order().join());

    outer: for (const x of graph.edges.get("a") ?? []) {
        for (const y of numbers("ab") ?? []) {
            if (x === "b" && y === 2) continue outer;
            if (y > 5) break outer;
            console.log(x, y);
        }
    }

    const lists: Record<string, number[] | undefined> = { p: [1, 2] };
    if (asked > 100) console.log("no");
    else for (const q of lists.p || []) for (const r of lists.q || []) console.log(q, r);
    for (const q of lists.p || []) for (const r of lists.p ?? []) console.log(q, r);
    for (const _ of numbers("none") ?? []) console.log("never");
    for (const letter of (lists.q ? "x" : undefined) ?? []) console.log(letter);
    console.log([...some("abc"), ...some("none")], asked);

    const size = 4;
    const parents = [...Array(size).keys()];
    parents[1] = parents[3]!;
    console.log(parents, [...new Array(2).keys()].length, [...Array(0).keys()]);
    try {
        console.log([...Array(-size).keys()]);
    } catch (error) {
        console.log(String(error));
    }
    {
        const Array = (count: number) => new Map([[count, "own"]]);
        console.log([...Array(3).keys()]);
    }
}
