// A generic class that makes objects of another one, with several types.

class TreeNode<K, V> {
    left: TreeNode<K, V> | null = null;
    right: TreeNode<K, V> | null = null;
    next: TreeNode<K, V> | null = null;

    constructor(
        public key: K,
        public value: V,
    ) {}
}

class TreeMap<K, V> {
    private root: TreeNode<K, V> | null = null;
    private last: TreeNode<K, V> | null = null;
    size = 0;

    constructor(private compare: (a: K, b: K) => number) {}

    set(key: K, value: V): this {
        if (!this.root) {
            this.root = this.make(key, value);
            return this;
        }
        let node = this.root;
        for (;;) {
            const order = this.compare(key, node.key);
            if (order === 0) {
                node.value = value;
                return this;
            }
            const next = order < 0 ? node.left : node.right;
            if (next) {
                node = next;
                continue;
            }
            const made = this.make(key, value);
            if (order < 0) node.left = made;
            else node.right = made;
            return this;
        }
    }

    private make(key: K, value: V): TreeNode<K, V> {
        const made = new TreeNode(key, value);
        if (this.last) this.last.next = made;
        this.last = made;
        this.size++;
        return made;
    }

    get(key: K): V | undefined {
        let node = this.root;
        while (node) {
            const order = this.compare(key, node.key);
            if (order === 0) return node.value;
            node = order < 0 ? node.left : node.right;
        }
        return undefined;
    }

    forEach(use: (value: V, key: K) => void) {
        const go = (node: TreeNode<K, V> | null) => {
            if (node) {
                go(node.left);
                use(node.value, node.key);
                go(node.right);
            }
        };
        go(this.root);
    }

    height(node = this.root): number {
        return node ? 1 + Math.max(this.height(node.left), this.height(node.right)) : 0;
    }
}

export function main() {
    const names = new TreeMap<number, string>((a, b) => a - b);
    for (let i = 0; i < 150; i++) names.set((i * 73) % 151, `v${i}`);
    names.set(3, "three");
    console.log(names.get(3), names.get(151), names.size, names.height());

    const counts = new TreeMap<string, number>((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    for (let i = 0; i < 40; i++) counts.set(`k${(i * 17) % 41}`, i);
    console.log(counts.get("k3"), counts.get("none"), counts.size, counts.height());

    const all: string[] = [];
    names.forEach((value, key) => {
        if (key % 30 === 0) all.push(`${key}: ${value}`);
    });
    let sum = 0;
    counts.forEach((value) => (sum += value));
    console.log(all.join(", "), sum);
}
