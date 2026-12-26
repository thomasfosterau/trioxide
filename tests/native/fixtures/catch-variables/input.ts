// A `var` in a `catch` that has the name of its variable gives that one values, and declares another.
function inLoop(): unknown[] {
  const seen: unknown[] = [];
  try {
    throw "thrown";
  } catch (it) {
    seen.push(it);
    for (var it: any = "first"; it !== "last"; it = "last") seen.push(it);
    seen.push(it);
  }
  return [...seen, it];
}

function inBlock(): unknown[] {
  try {
    throw 1;
  } catch (it) {
    const read = () => it;
    {
      var it: any = 2;
    }
    const inner = read();
    try {
      throw 3;
    } catch (it) {
      var it: any = [it, 4];
      return [inner, it, read(), outside()];
    }
  }
  function outside(): unknown {
    return it;
  }
}

function overKeys(): unknown[] {
  try {
    throw "thrown";
  } catch (key) {
    for (var key in { a: 1, b: 2 });
    return [key, own()];
  }
  function own(): unknown {
    return key;
  }
}

/** Only the outer variable is read. */
function outside(): unknown {
  try {
    throw "thrown";
  } catch (it) {
    var it: any = "in the catch";
  }
  return typeof it;
}

export function main(): void {
  console.log(inLoop(), inBlock(), overKeys(), outside());
}
