// Whoever awaits a promise or goes through a generator can call the methods of what comes out, and
// promises call `then`. So those methods must keep their code.

class Saver {
  constructor(readonly name: string) {}
  save(done: (text: string) => void) {
    done(`saved ${this.name}`);
  }
}

class Later {
  constructor(readonly name: string) {}
  then(done: (length: number) => void) {
    done(this.name.length);
  }
}

const saver = async (name: string) => new Saver(name);

async function store(name: string) {
  return {
    save(done: (text: string) => void) {
      done(`stored ${name}`);
    },
  };
}

function* steps(name: string) {
  yield 1;
  return {
    save(done: (text: string) => void) {
      done(`step ${name}`);
    },
  };
}

async function later(name: string) {
  return new Later(name);
}

async function lying(name: string) {
  return {
    then(done: (text: string) => void) {
      done(name + '!');
    },
  } as unknown as string;
}

async function ignored(log: string[]) {
  return {
    then(done: () => void) {
      log.push('then');
      done();
    },
  };
}

export async function main() {
  const log: string[] = [];
  (await saver('a')).save((text) => log.push(text));
  (await store('b')).save((text) => log.push(text));
  const generator = steps('c');
  generator.next();
  const last = generator.next().value;
  if (typeof last === 'object') last.save((text) => log.push(text));
  ignored(log);
  console.log(await later('abc'), await lying('d'));
  const names = ['e', 'fg'];
  const lengths: unknown[] = await Promise.all(names.map((name) => later(name)));
  const texts = await Promise.all(names.map((name) => lying(name)));
  console.log(typeof lengths[0], lengths.join(), typeof texts[0], texts.join());
  console.log(log.join());
}
