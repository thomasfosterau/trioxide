// `switch` over Strings, which is compared with all cases at once.

function plain(key: unknown): string {
  switch (key) {
    case "children":
    case "style":
      return "skipped";
    case "a\"b\\\n":
      return "escaped";
    case "":
      return "empty";
    case "children":
      return "never";
    case "onClick":
      return "event";
    default:
      return typeof key;
  }
}

function falls(key: string): string[] {
  const out: string[] = [];
  switch (key) {
    default:
      out.push("default");
    case "one":
      out.push("one");
    case "two":
      out.push("two");
      break;
    case "three":
      out.push("three");
    case "four":
    case "five":
      out.push("five");
  }
  return out;
}

function mixed(key: unknown): number {
  switch (key) {
    case "1":
      return 1;
    case 1:
      return 2;
    case "é":
      return 3;
    case "2":
      return 4;
    case "3":
      return 5;
  }
  return 0;
}

export function main(): void {
  const wide = "stylé€".slice(0, 4) + "e";
  for (const key of ["children", "style", wide, "sty" + "le", 'a"b\\\n', "", "onClick", "onclick", 5, null, undefined, {}]) {
    console.log(plain(key));
  }
  for (const key of ["one", "two", "three", "four", "five", "six"]) console.log(falls(key).join());
  console.log(["1", 1, "é", "2", "3", "4"].map(mixed));
}
