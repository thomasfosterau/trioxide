class Node<T> {
    next: Node<T> | null = null;
    left: Node<T> | null = null;
    right: Node<T> | null = null;
    constructor(public value: T) {}
}

class Queue<T> {
    private first: Node<T> | null = null;
    private last: Node<T> | null = null;
    size = 0;
    push(value: T): this {
        const node = new Node(value);
        if (this.last) this.last.next = node;
        else this.first = node;
        this.last = node;
        this.size++;
        return this;
    }
    *values(): Generator<T> {
        for (let at = this.first; at; at = at.next) yield at.value;
    }
}

class Tree<K> {
    root: Node<K> | null = null;
    compared = 0;
    constructor(private compare: (a: K, b: K) => number) {}
    add(key: K): boolean {
        const made = new Node(key);
        if (!this.root) {
            this.root = made;
            return true;
        }
        let at = this.root;
        for (;;) {
            const order = this.compare(key, at.value);
            this.compared++;
            if (order === 0) return false;
            const next = order < 0 ? at.left : at.right;
            if (next) {
                at = next;
                continue;
            }
            if (order < 0) at.left = made;
            else at.right = made;
            return true;
        }
    }
    keys(): K[] {
        const all: K[] = [];
        const visit = (at: Node<K> | null): void => {
            if (!at) return;
            visit(at.left);
            all.push(at.value);
            visit(at.right);
        };
        visit(this.root);
        return all;
    }
}

/** Its function replaces itself while it runs. */
class Once {
    calls: string[] = [];
    run: (text: string) => string;
    constructor() {
        const own = "first";
        this.run = (text) => {
            this.run = (other) => `later ${other}`;
            this.calls.push(own);
            return `${own} ${text} ${this.calls.join()}`;
        };
    }
}

interface Item {
    name: string;
    parts: Item[];
}

function grouped(count: number): Item[] {
    const roots: Item[] = [];
    const all = new Map<string, Item>();
    for (let index = 0; index < count; index++) {
        const item: Item = { name: `item ${index}`, parts: [] };
        all.set(item.name, item);
        const parent = all.get(`item ${(index - 1) >> 1}`);
        if (parent && index > 0) parent.parts.push(item);
        else roots.push(item);
    }
    return roots;
}

/** What the program uses after it is kept, in several ways. */
function kept(): string {
    const list: Item[] = [];
    const one: Item = { name: "one", parts: [] };
    const { parts } = one;
    list.push(one);
    parts.push({ name: "part", parts: [] });

    const two: Item = { name: "two", parts: [] };
    for (let index = 0; index < 2; index++) list.push(two);
    let three: Item = { name: "three", parts: [] };
    const later = () => three.name;
    list.push(three);
    three = { name: "four", parts: [] };

    const five: Item = { name: "five", parts: [] };
    try {
        list.push(five);
        throw new Error("no");
    } catch {
        five.name += "!";
    } finally {
        five.parts.push(five);
    }
    let six: Item = { name: "six", parts: [] };
    let other = six;
    other.name = "seven";
    list.push(other);
    other = { name: "eight", parts: [other] };
    list.push(other, other);
    const last = list[0];
    const pair = [last, last];
    list.push(...pair);
    const inner = six.parts;
    list.push(six);
    inner.push(two);
    for (let at = one; at.parts.length; at = at.parts[0]) list.push(at);
    return `${list.map((it) => `${it.name}:${it.parts.length}`).join()} ${later()} ${list[1] === list[2]}`;
}

/** A function that waits after it kept something. */
async function waiting(count: number): Promise<string> {
    const steps: Item[] = [];
    for (let index = 0; index < count; index++) {
        const step: Item = { name: `step ${index}`, parts: [] };
        if (index % 2) steps.push(step);
        else await null;
        step.name === "step 2" && steps.push(step);
        const other: Item = { name: `other ${index}`, parts: [] };
        steps.push(other);
        await null;
    }
    const all = { steps };
    await null;
    return all.steps.map((it) => it.name).join();
}

export async function main(): Promise<void> {
    const queue = new Queue<string>();
    queue.push("a").push("b").push("c");
    console.log([...queue.values()].join(), queue.size);
    const numbers = new Tree<number>((a, b) => a - b);
    const words = new Tree<string>((a, b) => a.length - b.length || (a < b ? -1 : 1));
    for (let index = 0; index < 12; index++) {
        numbers.add((index * 7) % 9);
        words.add("x".repeat((index * 5) % 7) + index);
    }
    console.log(numbers.keys().join(), numbers.compared);
    console.log(words.keys().join(), words.compared);
    const once = new Once();
    console.log(once.run("a"), once.run("b"), once.calls.length);
    console.log(JSON.stringify(grouped(7)));
    console.log(kept());
    const lists = Array.from({ length: 40 }, (_, index) => {
        const all: number[] = [];
        for (let count = 0; count < index; count++) all.push(count * index);
        const length = all.push(-1);
        return all.length === length && all.at(-1) === -1 ? all[index >> 1] : NaN;
    });
    console.log(lists.join());
    const holes: (number | undefined)[] = [1, , 3];
    console.log(holes.push(4), holes.push(5, 6), 1 in holes, holes.join());
    console.log(await waiting(4));
}
