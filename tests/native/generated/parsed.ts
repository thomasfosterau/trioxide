interface Part {
  tag: string;
  children: (Part | string)[];
  hidden?: false | { since: number };
}

function count(node: Part | string): number {
  if (typeof node === 'string') return node.length;
  let sum = node.hidden ? node.hidden.since : 0;
  for (const child of node.children) sum += count(child);
  return sum;
}

type Outcome = { value: Part | string } | { error: string };

function outcome(text: string): string {
  const it = JSON.parse(text) as Outcome;
  return 'error' in it ? it.error : `${count(it.value)}`;
}

console.log(outcome('{"value":{"tag":"p","children":["a"]}}'), outcome('{"error":"b"}'));
