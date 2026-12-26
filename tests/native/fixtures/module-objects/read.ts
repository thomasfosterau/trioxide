export const area = (it: { width: number; height: number }) => it.width * it.height;
export const twice = (n: number) => n * 2;
export let count = 0;
export const bump = () => ++count;
export function receiver(this: unknown) {
  return `${this}`;
}
export class Box {
  constructor(private side: number) {}
  size() {
    return this.side ** 2;
  }
}
export default 'read';
