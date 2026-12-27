// `map(…).join(…)`, which needs no list in between.

interface Row { name: string; price: number; tags?: string[] }

function render(rows: Row[]): string {
  return `<ul>${rows.map((row) => `<li>${row.name}: ${row.price}</li>`).join("")}</ul>`;
}

export function main() {
  const rows: Row[] = [{ name: "a", price: 1.5 }, { name: "b", price: 2, tags: ["x", "y"] }];
  console.log(render(rows), render([]));
  console.log(rows.map((row) => row.price).join(), rows.map((row, index) => index * 2).join(" + "));
  console.log(rows.map((row) => row.price > 1.6).join("|"), rows.map((row) => row.price > 1.6 ? "dear" : "cheap").join("/"));
  // What a function returns is added at once, also from a branch, a loop or a `try`.
  console.log(rows.map((row) => row.tags ? `<b>${row.name}</b>` : row.price > 1 ? row.name + "!" : "").join(" "));
  console.log(rows.map((row) => {
    if (!row.tags) return;
    for (const tag of row.tags) {
      if (tag === "y") return `${tag}${row.price}`;
    }
    return "none";
  }).join("|"));
  console.log(rows.map((row) => {
    try {
      if (row.price > 1.6) throw new Error(row.name);
      return "fine";
    } catch (error) {
      return `failed: ${(error as Error).message}`;
    } finally {
      row.price += 1;
    }
  }).join(", "));
  const joined_text = "outer";
  console.log(rows.map((row) => `[${(row.tags ?? []).map((tag) => `${tag}${joined_text}`).join("")}]`).join(joined_text === "outer" ? "" : "-"));
  const shout = (row: Row) => `${row.name.toUpperCase()}é→`;
  console.log(rows.map(shout).join("+"), rows.map((row) => row.name === "a").join(""));
  // `undefined` leaves nothing but its separator.
  console.log(rows.map((row) => row.tags?.[0]).join(","), rows.map((row) => row.tags?.map((it) => it + "!").join("&")).join(";"));
  const sparse: string[] = ["a", "b"];
  sparse[4] = "é";
  delete sparse[0];
  console.log(sparse.map((it) => it + it).join("-"), sparse.map((it, index) => index).join("→"));
  // The function changes the list and calls such code itself.
  const grown = [1, 2, 3];
  const seen: string[] = [];
  console.log(grown.map((it) => {
    if (it < 3) grown.push(it * 10);
    seen.push(grown.map((it) => it).join(""));
    return it;
  }).join(","), seen, grown.length);
  const shrunk = [1, 2, 3, 4];
  console.log(shrunk.map((it) => { shrunk.length = 2; return it; }).join("."));
  // Those that throw, and one that isn't only joined.
  try {
    console.log(rows.map((row) => row.tags!.length).join());
  } catch (error) {
    console.log((error as Error).message);
  }
  const names = rows.map((row) => row.name);
  console.log(names.join("+"), names);
  // An element that is an object has its text once the function has run for all.
  const log: string[] = [];
  console.log(rows.map((row) => { log.push(row.name); return { toString: () => { log.push("text"); return row.name; } }; }).join(), log.join());
  const separator = rows.length > 1 ? "::" : "";
  console.log(rows.map((row) => row.name).join(separator));
  // Too long, which shows once the function has run for all.
  let runs = 0;
  const large = "x".repeat(2 ** 28);
  try {
    console.log([1, 2, 3].map(() => { runs += 1; return large; }).join("").length);
  } catch (error) {
    console.log((error as Error).name, runs);
  }
}
