// Functions of a module that it both calls and passes around.

interface Row {
  id: number;
  name: string;
}

const log: string[] = [];

const spare = (): Row => ({ id: 0, name: "spare" });

const label = (row: Row): string => {
  if (row.id > 5) throw new RangeError(`no label for ${row.id}`);
  return `${row.name}${row.id}`;
};

function show(rows: Row[], use: (row: Row) => string): string {
  let out = "";
  for (const row of rows) out += use(row) + ";";
  return out;
}

async function find(id: number): Promise<Row> {
  if (id < 0) throw new Error("no row");
  return { id, name: "row" };
}

// Declared, and exported.
export function area(row: Row, factor: number): number {
  let sum = 0;
  for (let i = 0; i <= row.id; i++) sum += i * factor;
  return sum;
}

// It calls itself, and passes itself on.
const depth = (row: Row, step: (row: Row, step: never) => number): number =>
  row.id <= 0 ? 0 : 1 + depth({ ...row, id: row.id - 1 }, step);

interface Tree {
  row: Row;
  children: Tree[];
}

function visit(tree: Tree, use: (tree: Tree, level: number) => void, level: number): void {
  use(tree, level);
  for (const child of tree.children) visit(child, use, level + 1);
}

const print = (tree: Tree, level: number): void => {
  log.push(`${"-".repeat(level)}${tree.row.name}`);
};

// Functions with what the other one couldn't pass on.
const withDefault = (row: Row, suffix = "!"): string => row.name + suffix;
const withRest = (...rows: Row[]): number => rows.length;
const withPattern = ({ name }: Row): string => name;
function counted(this: unknown): number {
  return arguments.length;
}

interface Counter {
  id: number;
}
const Maker = function (id: number) {
  return { id };
} as unknown as { new (id: number): Counter; (id: number): Counter };

const makers: (() => Row)[] = [spare, () => ({ id: 1, name: "one" })];
const uses = new Map<string, (row: Row) => string>([
  ["label", label],
  ["pattern", withPattern],
  ["default", withDefault],
]);

// Called before it has a value.
const early = (): string => {
  try {
    return `${late(1)}`;
  } catch (error) {
    return `${error}`;
  }
};
log.push(early());
const late = (value: number): number => {
  for (const it of log) value += it.length;
  return value;
};
const lates: ((value: number) => number)[] = [late];

export async function main(): Promise<void> {
  const rows = makers.map((make) => make());
  rows.push(spare());
  log.push(show(rows, label), show(rows, (row) => row.name), label(rows[1]!));
  log.push((await find(-1).catch(spare)).name, (await find(3)).name);

  // It is still one function, with its own name.
  log.push(`${makers[0] === spare} ${makers.includes(spare)} ${uses.get("label") === label}`);
  log.push(`${spare.name} ${label.name} ${label.length} ${area.name} ${area.length} ${print.name}`);
  log.push(`${typeof label} ${Object.keys(label).length}`);

  for (const [name, use] of uses) log.push(`${name}: ${use({ id: 2, name: "two" })}`);
  log.push(withDefault(rows[0]!, "?"), withPattern(rows[0]!), `${withRest(...rows)}`);
  const rests: ((...rows: Row[]) => number)[] = [withRest];
  log.push(`${rests[0]!(rows[0]!)}`);
  const counters: ((...values: number[]) => number)[] = [counted];
  log.push(`${counters[0]!(1, 2, 3)} ${(counted as (...values: number[]) => number)(1, 2)}`);

  const areas: ((row: Row, factor: number) => number)[] = [area];
  log.push(`${area({ id: 4, name: "" }, 2)} ${areas[0]!({ id: 3, name: "" }, 3)}`);
  log.push(`${depth({ id: 7, name: "" }, depth as never)}`);

  const leaf = (name: string): Tree => ({ row: { id: 0, name }, children: [] });
  const tree: Tree = { row: { id: 0, name: "a" }, children: [leaf("b"), leaf("c")] };
  visit(tree, print, 0);
  print(tree, 3);

  const made: Counter[] = [new Maker(1), Maker(2)];
  const constructors = [Maker];
  made.push(new constructors[0]!(3), constructors[0]!(4));
  log.push(made.map((it) => it.id).join());

  for (const use of [() => label({ id: 9, name: "" }), () => show([{ id: 8, name: "" }], label)]) {
    try {
      log.push(use());
    } catch (error) {
      log.push(`${error}`);
    }
  }
  log.push(early() === `${lates[0]!(1)}` ? "same" : "different");
  console.log(log.join("\n"));
}
