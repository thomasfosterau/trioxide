export function* shared(n: number): Generator<string> {
  yield "shared " + n;
  if (n > 0) yield* shared(n - 1);
}
