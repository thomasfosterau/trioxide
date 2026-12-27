// Loops over generators whose bodies change the fields that the generators are reading from.

class Tree {
    left: Tree | null;
    right: Tree | null;
    items: number[] = [];
    constructor(readonly name: string, left: Tree | null = null, right: Tree | null = null) {
        this.left = left;
        this.right = right;
    }
    *names(): Generator<string> {
        if (this.left) yield* this.left.names();
        yield this.name + 1;
        yield this.name + 2;
        if (this.right) yield* this.right.names();
    }
    *numbers(): Generator<number> {
        for (const item of this.items) yield item;
        this.items.push(this.items.length);
        yield* this.items.values();
    }
}

function cut(tree: Tree): string {
    let out = "";
    for (const name of tree.names()) {
        out += name;
        tree.left = null;
        tree.right = new Tree("new" + out.length);
    }
    return out;
}

function emptied(tree: Tree): string {
    let out = "";
    for (const item of tree.numbers()) {
        out += item;
        if (item === 2) tree.items = [7, 8, 9, 10];
    }
    return out + tree.items.length;
}

export function main(): void {
    console.log(cut(new Tree("a", new Tree("b", new Tree("c")), new Tree("d"))));
    const tree = new Tree("a");
    tree.items = [1, 2, 3];
    console.log(emptied(tree), emptied(tree));
}
