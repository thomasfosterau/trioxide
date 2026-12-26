export class Side {
  declare count: number;
  start(count: number): void {
    this.count = count;
  }
  show(): string {
    return `${this.count}`;
  }
}
