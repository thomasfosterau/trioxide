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

// The first and last change places when one is taken, in a list that a field has.
class Queue {
  private heap: Task[] = [];

  add(task: Task): void {
    add(this.heap, task);
  }

  take(): Task | undefined {
    const first = this.heap[0];
    const last = this.heap.pop();
    if (last && this.heap.length > 0) {
      this.heap[0] = last;
      let index = 0;
      for (;;) {
        let least = index;
        for (const child of [2 * index + 1, 2 * index + 2]) {
          if (child < this.heap.length && this.heap[child].due < this.heap[least].due) least = child;
        }
        if (least === index) break;
        [this.heap[least], this.heap[index]] = [this.heap[index], this.heap[least]];
        index = least;
      }
    }
    return first;
  }
}

export function main() {
  const heap: Task[] = [];
  for (let i = 0; i < 9; i++) add(heap, { name: `task ${i}`, due: (i * 7) % 5 });
  const lines = [heap.map((it) => `${it.name}@${it.due}`).join(" ")];
  const queue = new Queue();
  for (const task of heap) queue.add(task);
  for (let it = queue.take(); it; it = queue.take()) lines.push(it.name);
  for (const it of tokens("some words of a text")) lines.push(`${it.start}:${it.text}`);
  return lines;
}
