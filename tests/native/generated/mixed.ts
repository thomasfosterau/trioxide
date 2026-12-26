interface Element {
  tag: string;
  children: Node[];
}

type Node = Element | string | number;

function render(node: Node): string {
  if (typeof node === 'string') return node;
  if (typeof node === 'number') return `${node}`;
  let out = `<${node.tag}>`;
  for (const child of node.children) out += render(child);
  return `${out}</${node.tag}>`;
}

const nested: Element = { tag: 'b', children: [1, 'one'] };
console.log(render({ tag: 'p', children: ['text ', nested] }));
