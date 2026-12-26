abstract class Shape {
  abstract area(): number;
  toString(): string {
    return `${this.constructor.name}(${this.area()})`;
  }
}

class Square extends Shape {
  constructor(private side: number) {
    super();
  }
  area(): number {
    return this.side ** 2;
  }
}

class Circle extends Shape {
  constructor(private radius: number) {
    super();
  }
  area(): number {
    return Math.round(Math.PI * this.radius ** 2);
  }
}

const Named = class {
  value = 1;
};

class Job {
  next?: Job;
  constructor(public id: number) {}
  describe(): string {
    return this.constructor.name + this.id;
  }
}

function nameOf(job: Job | undefined): string {
  try {
    return job!.constructor.name;
  } catch (error) {
    return (error as Error).message;
  }
}

export function main(): void {
  const shapes: Shape[] = [new Square(2), new Circle(1), new Square(3)];
  for (const shape of shapes) console.log(`${shape}`, shape.constructor.name.length);
  const named = new Named();
  console.log(named.constructor.name, named.value);
  const job = new Job(1);
  console.log(job.describe(), nameOf(job), nameOf(job.next));
}
