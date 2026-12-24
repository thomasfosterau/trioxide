class Point {
  constructor(public x: number, public y: number) {}
}

const points: Point[] = [];
for (let index = 0; index < 5; index++) points.push(new Point(5 - index, index));
let seen = 0;
if (points.some((point) => point.y === 3)) seen++;
points.forEach((point) => (seen += point.x));
points.sort((a, b) => a.x - b.x);
const found = points.find((point) => point.x > 1);
const widths = points.filter((point) => point.y > 0).map((point, index) => point.x * index);
widths.forEach((width) => {
  if (width === 0) return;
  seen += width;
});
console.log(seen, found?.y, widths.reduce((a, b) => a + b, 0), widths.map((it) => `${it}`));
