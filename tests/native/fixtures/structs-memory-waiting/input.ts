// The variables of async functions that wait are instances without objects, which collections while
// they wait must neither lose nor free early.

class Node {
  next: Node | undefined;
  constructor(readonly value: number) {}
}

class Job {
  readonly nodes: Node[] = [];
  parent: Job | undefined;
  constructor(readonly name: string) {}

  async add(value: number): Promise<Node> {
    const node = new Node(value);
    const last: Node | undefined = this.nodes[this.nodes.length - 1];
    await pause();
    if (last) last.next = node;
    this.nodes.push(node);
    return node;
  }

  async fill(count: number): Promise<number> {
    let first: Node | undefined;
    for (let i = 0; i < count; i++) {
      const node = await this.add(i);
      const step = i % 2 === 0 ? node : first;
      if (!first) first = node;
      try {
        await pause();
        if (i === 3) throw new Error(`${this.name} ${step?.value}`);
      } catch (error) {
        const message = (error as Error).message;
        await pause();
        console.log(message);
      }
      first.next ??= node;
    }
    let sum = 0;
    for (const node of this.nodes) {
      await pause();
      sum += node.value + (node.next?.value ?? 0);
    }
    return sum;
  }
}

function pause(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function garbage(): void {
  for (let i = 0; i < 5_000; i++) {
    const node = new Node(i);
    node.next = new Node(i + 1);
    node.next.next = node;
  }
}

async function child(parent: Job, index: number): Promise<number> {
  const job = new Job(`job ${index}`);
  job.parent = parent;
  const wait = async (count: number) => {
    const own = job;
    const filled = await own.fill(count);
    return filled + own.nodes.length;
  };
  const sum = await wait(index + 3);
  return sum + (job.parent === parent ? 1 : 0);
}

export async function main(): Promise<void> {
  const root = new Job('root');
  const sums = [0, 1, 2].map((index) => child(root, index));
  for (let i = 0; i < 5; i++) {
    await pause();
    garbage();
  }
  console.log((await Promise.all(sums)).join(' '));
}
