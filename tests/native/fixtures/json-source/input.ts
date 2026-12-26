// What `JSON.parse` tells a reviver about the text a value came from.
type Context = { source?: string };
type Reviver = (this: unknown, key: string, value: unknown, context: Context) => unknown;

const parse = JSON.parse as (text: string, reviver: Reviver) => unknown;

function sources(text: string): string[] {
  const seen: string[] = [];
  parse(text, (key, value, context) => {
    seen.push(`${key || "(root)"}: ${"source" in context ? context.source : "none"}`);
    return value;
  });
  return seen;
}

export function main(): void {
  console.log(sources("1.0"));
  console.log(sources(' [1.50, -0, 1e3, "a\\u0062", true, null, [], {"x": 9007199254740993}] '));
  // Only the last of several members with one name counts.
  console.log(sources('{"a": 1, "b": {"c": 2}, "a": 3.0}'));
  console.log(sources('{"__proto__": 1, "0": 2, "z": 3, "00": 4}'));

  const big = parse('{"id": 12345678901234567890, "n": 1}', (key, value, context) =>
    key === "id" ? BigInt(context.source!) : value,
  );
  console.log(big);

  // A value that the reviver has changed no longer comes from the text.
  const changed: string[] = [];
  parse('{"a": 1, "b": 2, "c": [3, 4], "d": 5}', function (key, value, context) {
    const holder = this as Record<string, unknown>;
    if (key === "a") {
      holder["b"] = 20;
      holder["c"] = [3, 4];
      holder["d"] = 5;
    }
    changed.push(`${key} ${JSON.stringify(value)} ${JSON.stringify(context)}`);
    return value;
  });
  console.log(changed);

  // Changing a list while it is walked.
  const list: string[] = [];
  parse("[1, 2, 3]", function (key, value, context) {
    if (key === "0") (this as unknown[]).length = 2;
    list.push(`${key} ${String(value)} ${JSON.stringify(context)}`);
    return value;
  });
  console.log(list);
  console.log(Object.getOwnPropertyDescriptor(parse("[1]", (_, value, context) => (value === 1 ? context : value)) as object, 0)?.value);
}
