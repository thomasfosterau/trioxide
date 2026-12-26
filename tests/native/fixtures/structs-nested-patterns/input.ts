class Vector {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

class Body {
  position = new Vector(1, 2);
  velocity: Vector;
  parent?: Body;
  constructor(
    public name: string,
    speed: number,
  ) {
    this.velocity = new Vector(speed, speed * 2);
  }
}

function describe({ name, position: { x, y }, velocity: { x: dx } }: Body): string {
  return `${name} at ${x},${y} moves ${dx}`;
}

const middle = ({ position: { x }, velocity: { y } }: Body) => (x + y) / 2;

export function main(): void {
  const body = new Body('moon', 3);
  const {
    position: { x, y },
  } = body;
  console.log(x, y);
  const {
    velocity: { x: dx, y: dy },
    name,
    position,
  } = body;
  console.log(dx, dy, name, position.x);
  console.log(describe(body), middle(body));
  const child = new Body('station', 5);
  child.parent = body;
  for (const { name, parent } of [body, child]) console.log(name, parent?.name);
  for (const {
    velocity: { x },
    name,
  } of [body, child]) {
    console.log(name, x);
  }
  let {
    position: { x: changed },
  } = child;
  changed += 1;
  console.log(changed, child.position.x);

  const config = { server: { host: 'localhost', port: { number: 80, open: true } }, debug: false };
  const {
    server: {
      host,
      port: { number, open },
    },
    debug,
  } = config;
  console.log(host, number, open, debug);
}
