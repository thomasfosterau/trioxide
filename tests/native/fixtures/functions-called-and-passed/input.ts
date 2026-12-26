// Functions inside others that are both called and used as values, which are then one function to
// everything that can compare them.

interface Tree {
  name: string;
  children: Tree[];
}

function collect(tree: Tree, visitor: (it: Tree, next: (it: Tree) => void) => boolean): string[] {
  const names: string[] = [];
  function walk(it: Tree): void {
    names.push(it.name);
    if (visitor(it, walk)) return;
    for (const child of it.children) walk(child);
  }
  walk(tree);
  return names;
}

function depths(tree: Tree): any {
  let deepest = 0;
  const measure = (it: Tree, depth: number = 1): number => {
    deepest = Math.max(deepest, depth);
    return it.children.reduce((sum, child) => sum + measure(child, depth + 1), depth);
  };
  const all = [tree, tree.children[0]].map((it) => measure(it));
  return { all, deepest, measure, again: measure(tree), same: [measure].includes(measure) };
}

function describe(this: unknown, prefix: string): string[] {
  const found: string[] = [];
  function note(first: unknown, second: unknown): string {
    found.push(`${prefix}${first}/${second}`);
    return prefix;
  }
  note(1, 2);
  (note as any)(3);
  (note as any)(4, 5, 6);
  (note as any)(...[7, 8]);
  note.call("unused", 9, 10);
  const held: any = note;
  (held as any).own = "property";
  const made = new held(11, 12);
  found.push(String((note as any).own), String(made instanceof held), String(held === note));
  found.push(note.name, String(note.length), typeof note, JSON.stringify(Object.keys({ note })));
  const expression = function (value: number): number {
    found.push(`expression ${value}`);
    return value > 0 ? expression(value - 1) : value;
  };
  expression(1);
  found.push(expression.name, String(expression.length), [2, 1].map(expression).join());
  return found;
}

function early(): string {
  const results: string[] = [];
  const attempt = (it: () => unknown): void => {
    try {
      results.push(String(it()));
    } catch (error) {
      results.push((error as Error).name);
    }
  };
  attempt(() => later(1));
  attempt(() => [1].map(later));
  const later = (value: number): number => value + results.length;
  attempt(() => later(1));
  attempt(() => [1].map(later));
  results.push(hoisted(2), [3].map(hoisted).join());
  function hoisted(value: number): string {
    return `${value} ${results.length}`;
  }
  return results.join(", ");
}

function uses(...given: unknown[]): string {
  function counted(_first?: unknown): number {
    return given.length + arguments.length;
  }
  return [counted(), counted(1), [1].map(counted as any)].join();
}

export function main(): void {
  const leaf = (name: string): Tree => ({ name, children: [] });
  const tree = { name: "a", children: [{ name: "b", children: [leaf("c")] }, leaf("d")] };
  console.log(collect(tree, () => false));
  console.log(collect(tree, (it, next) => {
    if (it.name !== "a") return false;
    next(it.children[1]!);
    return true;
  }));
  const { measure, ...rest } = depths(tree);
  console.log(rest, measure.name, measure.length, measure(tree, 10));
  console.log(describe("> "));
  console.log(early());
  console.log(uses(1, 2));
  const passed: unknown[] = [];
  collect(tree, (_, next) => passed.push(next) === 0);
  console.log(new Set(passed).size, typeof passed[0]);
}
