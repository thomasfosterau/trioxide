// Completions: `break`, `continue` and `return` through `finally`, labels, and `throw`.

function search(rows: string[][], wanted: string) {
  outer: for (const row of rows) {
    for (const cell of row) {
      try {
        if (cell === '') continue outer;
        if (cell === wanted) return row;
        if (cell === 'stop') break outer;
      } catch (error) {
        throw new Error(`failed: ${error}`, { cause: error });
      } finally {
        console.log(cell);
      }
    }
  }
  return null;
}

switch (search([['a'], ['', 'x'], ['b', 'c']], 'b')?.length) {
  case 1:
    console.log('one');
  case 2:
    console.log('two');
    break;
  default:
    console.log('none');
}
