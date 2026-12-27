// Objects that nothing changes, in lists that move them about and in ones that don't.

interface Task {
  readonly name: string;
  readonly due: number;
}

interface Token {
  readonly text: string;
  readonly start: number;
}

function add(heap: Task[], task: Task): void {
  heap.push(task);
  let index = heap.length - 1;
  while (index > 0) {
    const parent = (index - 1) >> 1;
    if (heap[parent].due <= heap[index].due) return;
    [heap[parent], heap[index]] = [heap[index], heap[parent]];
    index = parent;
  }
}

function tokens(text: string): Token[] {
  const found: Token[] = [];
  let start = 0;
  for (const word of text.split(" ")) {
    found.push({ text: word, start });
    start += word.length + 1;
  }
  return found;
}

export function main() {
  const heap: Task[] = [];
  for (let i = 0; i < 9; i++) add(heap, { name: `task ${i}`, due: (i * 7) % 5 });
  const lines = [heap.map((it) => `${it.name}@${it.due}`).join(" ")];
  for (const it of tokens("some words of a text")) lines.push(`${it.start}:${it.text}`);
  return lines;
}
