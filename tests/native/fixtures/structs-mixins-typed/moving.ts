export type Constructor<T = object> = new (...args: any[]) => T;

export function Moving<B extends Constructor>(Base: B) {
  class Moving extends Base {
    x = 0;
    y = 0;
    move(x: number, y: number) {
      this.x += x;
      this.y += y;
    }
  }
  return Moving;
}
