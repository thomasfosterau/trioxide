// Objects with several sorts of values, of which code also reads properties by calculated names.

type Row = { id: number; team: string; active: boolean; note?: string };

const rows: Row[] = Array.from({ length: 6 }, (_, i) => ({
    id: i,
    team: ["red", "blue", "green"][i % 3]!,
    active: i % 4 !== 0,
}));

function sorted(rows: Row[], column: string): number[] {
    const at = (row: Row) => (row as unknown as Record<string, unknown>)[column] as string | number | boolean;
    return [...rows].sort((a, b) => (at(a) < at(b) ? -1 : at(a) > at(b) ? 1 : 0)).map((it) => it.id);
}

function table(rows: Row[], columns: string[]): string {
    const text = (row: unknown, name: string) => String((row as Record<string, unknown>)[name]);
    return rows.map((row) => columns.map((name) => text(row, name)).join("|")).join("\n");
}

function missing(value: unknown, names: string[]): string[] {
    if (typeof value !== "object" || value === null) return ["not an object"];
    return names.filter((name) => !(name in value));
}

function grouped<K extends keyof Row>(rows: Row[], key: K): [string, number][] {
    const out = new Map<string, number>();
    for (const row of rows) {
        const name = String(row[key]);
        out.set(name, (out.get(name) ?? 0) + row.id);
    }
    return [...out];
}

function owned(row: Row, names: string[]): boolean[] {
    return names.map((name) => Object.hasOwn(row, name));
}

// These get properties by calculated names too, so they are dictionaries.
function changed(names: string[]): string {
    const some: Record<string, number | string> = { id: 1, team: "red" };
    for (const name of names) some[name] = name.length;
    delete some[names[0]!];
    return JSON.stringify(some);
}

export function main(): void {
    console.log(sorted(rows, "team"), sorted(rows, "active"), sorted(rows, "none"));
    const names: string[] = JSON.parse('["team", "id", "note", "active", "toString", "é"]');
    console.log(table(rows.slice(0, 2), names.slice(0, 4)));
    console.log(missing(rows[1], names), missing({ id: "x", team: 1 }, names), missing(1, names));
    console.log(typeof (rows[1] as unknown as Record<string, unknown>)[names[4]!]);
    console.log(owned(rows[2]!, names));
    console.log(grouped(rows, "team"), grouped(rows, "active"), grouped(rows, "note"));
    rows[1]!.note = "late";
    console.log(missing(rows[1], names), table(rows.slice(1, 2), names.slice(0, 4)), rows[1]);
    console.log(changed(names.slice(1, 4)));
    let sum = 0;
    for (const row of rows) if (row.active) sum += row.id;
    console.log(sum, Object.keys(rows[0]!), JSON.stringify(rows.slice(0, 2)));
}
