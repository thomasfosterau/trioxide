// Which variables Rust has where an async function waits: those of blocks, loops and `case`s, also with
// `var`.
async function blocks(p: any, k: number) {
  switch (k) {
    case 1: { let q = [k]; await p; console.log(q[0]); }
    case 2: let b = { k }; await p; console.log(b.k); break;
    case 3: var c: any = [k]; await p; console.log(c.length); break;
    case 4: const d = (() => ({ k }))(); await p; console.log((() => d.k)()); break;
    default: await p; console.log('default');
  }
  await p;
  { var e: any = { k }; await p; console.log(e.k); }
  await p;
  for (var i = 0, l: any = [k]; i < l.length; i++) await p;
  await p;
  for (var [g = function () {}] of [[]] as any) { await p; console.log(g.name); }
  await p;
}

async function loops(p: any) {
  for await (var x of [p, p]) console.log(x);
  for await (var [name = function () {}] of [[]] as any) console.log(name.name);
  for (var y of [1, 2]) await p;
  for (var z = 0; z < 2; z++) await p;
  for (var k in { a: 1 }) await p;
  await p;
  return [x, y, z, k];
}

async function leaves(p: any, isLong: boolean) {
  if (isLong) var list = [p, p];
  await p;
  try {
    var other = [p];
    await p;
    return other.length + (list?.length ?? 0);
  } finally {
    await p;
  }
}

export async function main() {
  const p = Promise.resolve(3);
  for (const k of [1, 2, 3, 4, 5]) await blocks(p, k);
  console.log(await loops(p), await leaves(p, true), await leaves(p, false));
}
