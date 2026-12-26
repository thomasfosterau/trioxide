export const first = (n: number) => n + 1;
export function second(n: number) {
  return n * 2;
}
export function whole(this: any) {
  return Object.keys(this).length;
}
