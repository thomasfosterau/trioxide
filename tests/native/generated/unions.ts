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
