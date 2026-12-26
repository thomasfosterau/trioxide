// What an arrow function without braces returns is out of sight where code that isn't followed
// calls it, and so are the functions in it.
type Context = { value?: number; render(): number | undefined };
type Column = { cell: (context: Context) => string | null; width?: number };

function defaults(extra: Partial<Column>): Column {
  return { cell: (context) => context.render()?.toString?.() ?? null, ...extra };
}

function assign(target: Record<string, unknown>, methods: Record<string, { fn: () => unknown }>): void {
  for (const [name, { fn }] of Object.entries(methods)) target[name] = fn;
}

export function main(): void {
  const table: Record<string, any> = {};
  assign(table, {
    getDefaults: { fn: () => defaults({ width: 3 }) },
    getSizes: { fn: () => ({ size: (context: Context) => context.value ?? -1 }) },
  });
  const { cell, width } = { ...table.getDefaults() };
  console.log(cell({ render: () => 5 }), cell({ render: () => undefined }), width);
  console.log(table.getSizes().size({ value: 7 }), table.getSizes().size({}));
}
