interface Tag { text: string }
interface Person { id: number; name: string; age?: number; tags: Tag[]; home: { city: string; zip: number | null } | null }
type Shape = { kind: "circle"; r: number } | { kind: "box"; w: number; h: number; name?: string };

const shared: Tag = { text: "shared" };
const people: Person[] = [
  { id: 1, name: "Ada", age: 36, tags: [shared, { text: "own" }], home: { city: "Hobart", zip: 7000 } },
  { id: 2, name: "Grace", tags: [shared], home: null },
];

function changesCopyOnly(): void {
  const copy = structuredClone(people);
  copy[0].name = "changed";
  copy[0].tags[0].text = "also changed";
  copy[0].tags.push({ text: "more" });
  if (copy[0].home) copy[0].home.city = "Launceston";
  console.log(people[0].name, people[0].tags.length, shared.text, people[0].home?.city);
  console.log(copy[0].name, copy[0].tags.length, copy[1].tags[0].text, copy[0].home?.city, copy[1].home);
  console.log(copy === people, copy[0].tags[0] === copy[1].tags[0], copy[0].tags[0] === shared);
  console.log(JSON.stringify(copy));
}

function keepsWhatIsMissing(): void {
  const shapes: Shape[] = [{ kind: "circle", r: 2 }, { kind: "box", w: 1, h: 2 }, { kind: "box", w: 3, h: 4, name: undefined }];
  const copy = structuredClone(shapes);
  copy.reverse();
  console.log(JSON.stringify(copy), shapes[0].kind, copy[0].kind);
  console.log(copy);
}

function collections(): void {
  const counts = new Map<string, number[]>([["b", [1, 2]], ["a", [3]]]);
  const counted = structuredClone(counts);
  counted.get("b")!.push(9);
  counted.set("c", []);
  console.log([...counts.keys()].join(), counts.get("b")!.length, [...counted.keys()].join(), counted.get("b")!.length);
  const seen = structuredClone(new Set([3, 1, 2]));
  seen.add(5);
  console.log([...seen].join());
  const byName: Record<string, { n: number }> = {};
  for (const name of ["x", "10", "2"]) byName[name] = { n: name.length };
  const copied = structuredClone(byName);
  copied["x"].n = 100;
  console.log(Object.keys(copied).join(), byName["x"].n, copied["x"].n);
}

function primitives(): void {
  const list = [1.5, NaN, -0];
  const copy = structuredClone(list);
  copy[0] = 7;
  console.log(list[0], copy[0], Object.is(copy[2], -0), copy.length);
  console.log(structuredClone("text"), structuredClone(4), structuredClone(null), structuredClone(undefined));
  const grid = structuredClone(Array.from({ length: 3 }, () => new Array<number>(2).fill(1)));
  grid[0][0] = 5;
  console.log(grid.map((row) => row.join(" ")).join("/"));
}

interface Node { name: string; children: Node[]; parent: Node | null }
function cycles(): void {
  const root: Node = { name: "root", children: [], parent: null };
  root.children.push({ name: "leaf", children: [], parent: root });
  const copy = structuredClone(root);
  console.log(copy.children[0].parent === copy, copy !== root, copy.children[0].name);
}

class Point { constructor(public x: number, public y: number) {} sum(): number { return this.x + this.y; } }
function classes(): void {
  const copy = structuredClone(new Point(1, 2));
  console.log(copy instanceof Point, copy.x, copy.y, typeof (copy as Partial<Point>).sum);
}

function errors(): void {
  const handlers = { name: "h", run: () => 1 };
  try {
    structuredClone(handlers);
  } catch (error) {
    console.log((error as Error).name);
  }
}

export function main(): void {
  changesCopyOnly();
  keepsWhatIsMissing();
  collections();
  primitives();
  cycles();
  classes();
  errors();
}
