// Splitting what may be `undefined`, which throws.
const comma = /,\s*/;

function parts(texts: string[], index: number): number {
  let all: string[];
  all = texts[index].split("/");
  while (all.length > 1 && all[all.length - 1] === "") all.pop();
  return all.length;
}

function fields(line?: string): string {
  return line!.split(comma).map((it) => it.trim()).join("|") + line!.split(/(b)/).length;
}

function tag(kind: "a/b" | "c" | undefined): string[] {
  const list = kind!.split("/");
  list.push("end");
  return [...list, ...kind!.split(/\//)];
}

const seen: string[] = [];
function separator(): string {
  seen.push("separator");
  return "/";
}

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

export function main(): void {
  const texts = ["a/b//", "", "one"];
  for (let index = 0; index <= texts.length; index++) attempt(() => parts(texts, index));
  attempt(() => fields("a,  b ,c"));
  attempt(() => fields());
  attempt(() => tag("a/b"));
  attempt(() => tag("c"));
  attempt(() => tag(undefined));
  attempt(() => texts[1].split(separator()).length);
  attempt(() => texts[7].split(separator()).length);
  console.log(seen);
}
