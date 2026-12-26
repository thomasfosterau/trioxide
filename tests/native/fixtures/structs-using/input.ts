// `using` frees instances of classes that are structs. Node 22 can't run this.
const log: string[] = [];

class Lock {
  static held = 0;
  constructor(readonly name: string) {
    Lock.held++;
  }
  rename(suffix: string): string {
    return this.name + suffix;
  }
  [Symbol.dispose](): void {
    Lock.held--;
    log.push(`free ${this.name}`);
  }
}

class Connection {
  constructor(readonly name: string) {}
  async [Symbol.asyncDispose](): Promise<void> {
    await null;
    log.push(`close ${this.name}`);
  }
}

function work(): string {
  using first = new Lock("first");
  using second = new Lock("second");
  log.push(`work ${Lock.held}`);
  return first.rename("!") + second.name;
}

async function connect(): Promise<void> {
  await using connection = new Connection("a");
  log.push(`use ${connection.name}`);
}

export async function main() {
  console.log(work(), Lock.held, log.join());
  const lock = new Lock("own");
  lock[Symbol.dispose]();
  await connect();
  console.log(Lock.held, log.join());
}
