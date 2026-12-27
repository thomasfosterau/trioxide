// `new Map(…)` and `new Set(…)` of things that the compiler knows nothing of but how to go
// through them.

/** Some value, whose type the program doesn't say. */
function parsed(text: string): any {
  return JSON.parse(text);
}

function* numbers(): Generator<any> {
  try {
    yield 1;
    yield -0;
    yield 0;
    yield NaN;
    yield NaN;
  } finally {
    console.log("closed");
  }
}

function attempt(run: () => unknown) {
  try {
    console.log(run());
  } catch (error) {
    console.log(String(error));
  }
}

function counted(names: any) {
  const seen = new Set(names);
  seen.add("last");
  const all = [];
  for (const name of seen) all.push(name);
  return `${seen.size} ${all.join()} ${seen.has("a")} ${seen.delete("a")} ${seen.has("a")}`;
}

function described(entries: any) {
  const found = new Map(entries);
  found.set("own", found.size);
  const all = [];
  for (const [key, value] of found) all.push(`${String(key)}=${value}`);
  return `${all.join()} ${found.get("a")} ${found.has("b")}`;
}

/** Entries that note how they are read. */
function noted(log: string[]): any {
  let at = 0;
  return {
    [Symbol.iterator]: () => ({
      next: () => {
        log.push(`next ${at}`);
        const index = at++;
        const value = {
          get 0() {
            log.push(`key ${index}`);
            return index;
          },
          get 1() {
            log.push(`value ${index}`);
            if (index === 2) throw new Error("no value");
            return index * 2;
          },
        };
        return { done: false, value };
      },
      return: () => {
        log.push("return");
        return {};
      },
    }),
  };
}

export function main() {
  const names = parsed('["a", "b", "a", 1, null]');
  attempt(() => counted(names));
  attempt(() => counted(parsed("null")));
  attempt(() => counted(undefined));
  attempt(() => counted(parsed('"aab"')));
  attempt(() => counted(numbers()));
  attempt(() => counted(new Set(names)));
  attempt(() => counted(new Map([["a", 1]])));
  attempt(() => counted(parsed("5")));
  attempt(() => counted(parsed("{}")));

  attempt(() => described(parsed('[["a", 1], ["b"], ["a", 2, 3], {"0": "o", "1": "p"}]')));
  attempt(() => described(parsed("null")));
  attempt(() => described(new Map<any, any>([["a", { toString: () => "it" }]])));
  attempt(() => described(Object.entries(parsed('{"b": 1, "a": [2]}'))));
  attempt(() => described(parsed('[["a", 1], "bc"]')));
  attempt(() => described(parsed("[1]")));
  attempt(() => described(parsed("true")));
  const log: string[] = [];
  attempt(() => described(noted(log)));
  console.log(log.join());

  const row = parsed('{"imports": ["x", "y"]}');
  const imports = new Set(row?.imports);
  const missing = new Set(row.missing?.imports);
  for (const it of ["y", "z"]) imports.add(it), missing.add(it);
  console.log([...imports].join(), [...missing].join(), imports.size + missing.size);
  const key = {};
  const kept = new Map(parsed("[]"));
  kept.set(key, kept);
  console.log(kept.get(key) === kept, kept.get({}), new Set([key, key].concat(parsed("[1]"))).size);
}
