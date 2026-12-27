// Lists of numbers, texts and booleans that code which doesn't know their type changes.

type Change = (list: any) => any;

const changes: Record<string, Change> = {
  push: (list) => list.push(0.5),
  unshift: (list) => list.unshift(7, 8),
  splice: (list) => list.splice(1, 2, 9),
  fill: (list) => list.fill(6, 1),
  pop: (list) => [list.pop(), list.shift()],
  reverse: (list) => list.reverse().length,
  sort: (list) => list.sort().length,
  lengthen: (list) => (list.length += 2),
  shorten: (list) => (list.length = 1),
  far: (list) => (list[list.length + 2] = 0),
  delete: (list) => delete list[1],
};

function describe(list: number[]): string {
  let total = 0;
  let text = "";
  for (let i = 0; i < list.length; i++) total += list[i];
  for (const it of list) text += `${it === undefined ? "none" : it + 1} `;
  return `${total} ${text}${list.length} ${list.indexOf(9)} ${1 in list}`;
}

export function main() {
  const lines: unknown[] = [];
  for (const [name, change] of Object.entries(changes)) {
    const list = [3, 1, 2, 10];
    const shared = list;
    let largest = 0;
    for (let i = 0; i < list.length; i++) largest = Math.max(largest, list[i]);
    lines.push(name, change(list), describe(list), list, largest);
    shared.push(4);
    lines.push(change(list), describe(shared), JSON.stringify(list), Math.max(...shared));
  }
  return lines;
}
