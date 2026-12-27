type Expr = { type: 'lit'; value: number } | { type: 'neg'; arg: Expr } | { type: 'add'; left: Expr; right: Expr };

function evaluate(it: Expr): number {
  switch (it.type) {
    case 'lit':
      return it.value;
    case 'neg':
      return -evaluate(it.arg);
    case 'add':
      return evaluate(it.left) + evaluate(it.right);
  }
}

const one: Expr = { type: 'lit', value: 1 };
const sum: Expr = { type: 'add', left: one, right: { type: 'neg', arg: one } };
console.log(evaluate(sum), JSON.stringify(sum));

type Direction = 'north' | 'east' | 'south' | 'west';

const DIRECTIONS: readonly Direction[] = ['north', 'east', 'south', 'west'];
const STEPS: Record<Direction, number> = { north: -1, east: 1, south: 1, west: -1 };

function turned(from: Direction, isLeft: boolean): Direction {
  const index = DIRECTIONS.indexOf(from) + (isLeft ? 3 : 1);
  return DIRECTIONS[index % 4];
}

let direction: Direction = 'north';
let steps = 0;
for (let i = 0; i < 9; i++) {
  steps += STEPS[direction];
  direction = turned(direction, i % 4 === 0);
}
console.log(direction, steps, direction === 'south');

interface Entry {
  readonly label: string | null;
  readonly score: number | null;
}

function scored(entries: readonly Entry[]): number | null {
  let best: number | null = null;
  for (const { label, score } of entries) {
    if (label !== null && score !== null && (best === null || score > best)) best = score + label.length;
  }
  return best;
}
console.log(scored([{ label: 'a', score: 2 }, { label: null, score: null }]) ?? -1);
