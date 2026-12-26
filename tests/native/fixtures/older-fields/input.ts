// Classes that TypeScript and esbuild compiled for a target before ES2022.
import * as compiled from "./typescript.js";
import { Either, Meter, Plain } from "./esbuild.js";

const { Queue, Named, Defined, Late, Temperature, nested, default: Secretive } = compiled;

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).constructor.name;
  }
}

export function main(): void {
  const queue = new Queue("first").push(1, 2, 3);
  console.log(queue, Object.keys(queue), queue.isFull(), queue.shift(), queue.removed);
  console.log(queue.describe(), queue.describe.name, queue.counts(), queue.removed);
  const other = new Queue("other", 5);
  other.swap(queue);
  console.log(other.shift(), queue.shift(), queue.is(other), queue.is({}), other.push(7).isFull());
  console.log(Queue.made, Queue.last, Object.keys(Queue), Queue.of("a", "b").length, Queue.made);
  console.log(attempt(() => Queue.prototype.shift.call({} as never)));
  console.log(attempt(() => Queue.prototype.push.call({} as never, 1 as never)));

  const named = new Named("n");
  console.log(named, Object.keys(named), named.own(), named.push(4).size, Named.length, Queue.length);
  const defined = new Defined();
  console.log(defined, Object.keys(defined), defined.level);
  console.log(new Late(3), new Late(4).x());

  const [One, Two] = [nested(1), nested(2)];
  const one = new One();
  console.log(one.inner().sum(), one.inner().sum(), One.is(one), Two.is(one), One.is(one.inner()));
  const anonymous = new Secretive();
  console.log(anonymous.reveal(), Secretive.name, anonymous);
  console.log(new Temperature().heat(5), Temperature.from("20.5 C").heat(1));

  const [meter, second] = [new Meter(), new Meter()];
  console.log(meter, Object.keys(meter), meter.run(second), second.run(meter), Meter.made());
  console.log(meter.same(second), meter.same({}), meter.handle(), meter.handle.name, Meter.size);
  console.log(attempt(() => Meter.prototype.run.call({} as never, meter)));
  console.log(new Either(true), new Either(false));
  const plain = new Plain({ a: 1 });
  console.log(plain, plain.read("a"), plain.cached("a"), plain.cached("a"), Object.keys(plain));
}
