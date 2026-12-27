// `var`s that nothing reads while they are `undefined`, next to those that something does.
function twice(items: number[]) {
  var total = 0;
  for (var i = 0; i < items.length; i++) total += items[i]!;
  for (var i = 0, last = -1; i < items.length; i++) last = i;
  return total + last;
}

function found(items: number[], wanted: number) {
  var at;
  for (var i = 0; i < items.length; i++) if (items[i] === wanted) at = i;
  return at;
}

function inBranches(flag: boolean) {
  var size;
  if (flag) size = 1;
  else size = 2;
  return size;
}

function captured(count: number) {
  var step = count + 1;
  const next = () => step * 2;
  return next() + next();
}

function capturedEarly() {
  const read = () => late;
  const first = read();
  var late = 1;
  return [first, read()];
}

function thrown(text: string) {
  try {
    JSON.parse(text);
    var size = text.length;
  } catch {
    return size;
  }
  return size;
}

export function main() {
  const items = [1, 2, 3];
  console.log(twice(items), found(items, 2), inBranches(items.length > 2));
  console.log(captured(2), capturedEarly(), thrown('1'), thrown('{'));
}
