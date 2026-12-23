// TypeScript's older decorators, with parameters and emitted metadata.
const log: string[] = [];

function trace(label: string): any {
  log.push(`evaluate ${label}`);
  return (target: any, key?: PropertyKey, rest?: any) => {
    const where = typeof target === 'function' ? target.name : 'prototype';
    log.push(`apply ${label} to ${where}.${String(key)} (${typeof rest})`);
  };
}

@trace('class')
class Traced {
  @trace('field') field = 1;
  @trace('static') static shared = 2;
  @trace('getter') get value() { return this.field; }
  @trace('method') method(@trace('parameter 0') a: number, b: string, @trace('parameter 2') c: boolean) {
    return [a, b, c];
  }
  constructor(@trace('constructor parameter') public readonly name: string) {}
}

const container = new Map<string, new (...args: any[]) => unknown>();

function injectable(name: string) {
  return <T extends new (...args: any[]) => object>(target: T) => {
    container.set(name, target);
    return class extends target {
      injected = name;
    };
  };
}

@injectable('service')
class Service {
  static instance = new Service(1);
  constructor(public size: number) {}
  clone() { return new Service(this.size + 1); }
}

function enumerable(value: boolean) {
  return (_target: object, _key: string, descriptor: PropertyDescriptor) => {
    descriptor.enumerable = value;
  };
}

function memoize(_target: object, key: string, descriptor: PropertyDescriptor): PropertyDescriptor {
  const { get } = descriptor;
  return {
    configurable: true,
    get(this: object) {
      log.push(`compute ${key}`);
      const value = get!.call(this);
      Object.defineProperty(this, key, { value });
      return value;
    },
  };
}

class Shape {
  constructor(private side: number) {}
  @memoize get area() { return this.side ** 2; }
  @enumerable(true) visible() {}
  hidden() {}
}

export function main() {
  console.log(log.splice(0).join('\n'));
  const traced = new Traced('name');
  console.log(traced.method(1, 'b', true), traced.value, traced.name, Traced.shared);
  const service = new Service(5);
  console.log(service instanceof container.get('service')!, service.clone().size, Object.keys(service));
  console.log(Service.instance.size, Service === container.get('service'));
  const shape = new Shape(4);
  console.log(shape.area, shape.area, log.join(), Object.keys(Shape.prototype));

  const metadata: [string, unknown, unknown][] = [];
  // What `emitDecoratorMetadata` calls, as the reflect-metadata package does.
  (Reflect as any).metadata = (key: string, value: unknown) => (_: object, member?: string) => {
    metadata.push([key, member, value]);
  };
  const mark: any = () => {};
  @mark
  class Typed {
    @mark count!: number;
    @mark shape?: Shape;
    @mark list(_a: string[], _b: () => void, _c: 'x' | 'y'): Promise<void> { return Promise.resolve(); }
    constructor(_shape: Shape) {}
  }
  console.log(Typed.name, metadata);
}
