// An assignment to an object that isn't known evaluates to the instance itself.
class Point { x = 1; up(): number { return ++this.x; } }
const store: any = Object({});
export function main(): void {
  const p = (store.point = new Point());
  p.up();
  let q: Point | undefined;
  q = store.other = new Point();
  q.up(); q.up();
  console.log(p.x, store.point.x, store.point === Object(p), q.x, store.other.x);
}
