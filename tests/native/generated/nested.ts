export function sums(count: number) {
  let total = 0;
  const step = 2;
  const add = (x: number) => {
    total += x * step;
  };
  function countDown(from: number) {
    if (from === 0) return;
    add(from);
    countDown(from - 1);
  }
  countDown(count);
  return total;
}

// Functions used as values stay objects.
export function kept(label: string) {
  const early = () => later();
  const later = () => label;
  const passed = () => label;
  return [early(), passed];
}
