export function replace(target: { read(): number }): void {
  target.read = () => -1;
}
