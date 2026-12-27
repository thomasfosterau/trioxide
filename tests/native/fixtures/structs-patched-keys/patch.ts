export function patch(kind: Function): void {
  kind.prototype.push = function (this: unknown[], it: unknown): number {
    this[this.length] = `pushed ${it}`;
    return this.length;
  };
  (kind as unknown as { of: unknown }).of = () => "own";
}
