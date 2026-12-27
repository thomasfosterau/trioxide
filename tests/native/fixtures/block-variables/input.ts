// `var`s that could be `let`s, next to those that can't.

function inLoops(items: string[]): string[] {
  var out: string[] = [];
  for (var i = 0, all = items.length; i < all; i++) {
    var item = items[i] + i;
    if (i === 1) {
      var only = item + "!";
      out.push(only);
      continue;
    }
    out.push(item);
  }
  for (var key in { a: 1, b: 2 }) out.push(key);
  for (var [index, value] of items.entries()) {
    var twice = value + value;
    out.push(twice + index);
  }
  return out;
}

function keepsValues(): unknown[] {
  var seen: unknown[] = [];
  for (var i = 0; i < 3; i++) {
    seen.push(typeof kept);
    var kept = i;
    var empty: number | undefined;
    seen.push(empty);
    empty = i;
  }
  seen.push(i, kept);
  if (seen.length > 100) {
    var never = 1;
  }
  seen.push(never);
  return seen;
}

function sharedByIterations(): number[] {
  var made: (() => number)[] = [];
  for (var i = 0; i < 3; i++) {
    var double = i * 2;
    made.push(() => double + i);
  }
  return made.map((it) => it());
}

function captured(): number[] {
  var out: number[] = [];
  if (out.length === 0) {
    var count = 1;
    var more = () => ++count;
    out.push(more(), more(), count);
  }
  out.push(early());
  var late = 5;
  function early(): number {
    return typeof late === "undefined" ? -1 : late;
  }
  out.push(early());
  return out;
}

function switches(kind: string): string {
  switch (kind) {
    case "a":
      var text = "first";
      return text + typeof other;
    case "b":
      var other = 2;
    case "c":
      return `${typeof other} ${other}`;
    default:
      var last = kind.length;
      last += 1;
      return kind + last;
  }
}

function caught(): string {
  try {
    throw "thrown";
  } catch (error) {
    var error: any = "assigned";
    var inside = error + "!";
    return inside;
  } finally {
    var end = "end";
    console.log(end);
  }
}

function* steps() {
  var step = 1;
  while (step < 4) {
    var given: number = yield step;
    step += given;
  }
}

/** These are never read while they are `undefined`, but not only in the block. */
function counters(items: number[]): number[] {
  var total = 0;
  for (var i = 0; i < items.length; i++) total += items[i]!;
  for (var i = 0, last = -1; i < items.length; i++) last = i;
  return [total, last, i];
}

/** Counts on after a loop that may not run, past the largest index, and with halves. */
function countsOn(items: number[], by: number): unknown[] {
  for (var i = 0; i < items.length; i++) if (items[i]! < 0) break;
  for (var j = 4294967294; j < 4294967298; j++) i += 1;
  for (var k = 0; k < 2; k += by) i++;
  return [i, j, k, 1 / (i * 0 - 0), items[i - 9]];
}

/** And these may be. */
function maybe(items: number[], wanted: number): unknown[] {
  var at;
  for (var i = 0; i < items.length; i++) if (items[i] === wanted) at = i;
  try {
    JSON.parse(items.length > 2 ? "1" : "{");
    var size = items.length;
  } catch {
    return [at, typeof size, size];
  }
  return [at, size];
}

/** Loops whose `var`s are given what is in lists and collections, which other `var`s hold. */
function merged(classes: any[]): string {
  var parts: string[] = [];
  var places: Map<string, number[]> = new Map();
  function append(part: string): void {
    var index = parts.length;
    parts.push(part);
    var others = places.get(part);
    if (others) others.push(index);
    else places.set(part, [index]);
  }
  for (var item of classes) {
    if (typeof item === "string") {
      for (var part of ("" + item).match(/[^ ]+| /g) || []) append(part);
      continue;
    }
    for (var key in item) {
      for (var name of key.split(/ +/)) {
        var found = places.get(name);
        if (!found) continue;
        places.delete(name);
        for (var index of found) {
          if (index < parts.length - 1) parts[index] = parts[index + 1] = item[key];
          else parts.pop();
        }
      }
    }
  }
  var counts = "";
  for (var [text, all] of places) counts += text + all.length;
  for (var [at, value] of parts.entries()) if (value === "") counts += at;
  return parts.join("") + "|" + counts;
}

export function main(): void {
  console.log(counters([1, 2, 3]), counters([]));
  console.log(countsOn([1, -1], 0.5), countsOn([], 1));
  console.log(maybe([1, 2, 3], 2), maybe([1, 2, 3], 4), maybe([1], 1), maybe([], 1));
  console.log(merged(["a b c a", { "a  c": "" }, "d a", { d: "x", no: "y" }, "b"]), merged([]));
  console.log(inLoops(["x", "y", "z"]));
  console.log(keepsValues(), sharedByIterations(), captured());
  console.log(["a", "b", "c", "dd"].map(switches), caught());
  const running = steps();
  console.log(running.next(), running.next(2), running.next(5));
}
