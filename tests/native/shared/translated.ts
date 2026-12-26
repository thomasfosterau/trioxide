import { createServer } from "node:http";

const sessions = new Map<string, number>();
const settings = { greeting: "Hello" };
const totals: Record<string, number> = {};
const names = ["a", "b"];
names.push("c");
let last: string | undefined;
let unchanged = 1;
unchanged += 1;

class Counter {
  static count = 0;
  next() {
    return (last = `${unchanged}`);
  }
}

createServer((req, res) => {
  const url = req.url ?? "/";
  sessions.set(url, (sessions.get(url) ?? 0) + 1);
  totals[url] = names.length;
  Counter.count++;
  const names2 = [settings.greeting];
  names2.push(new Counter().next());
  res.end(names2.concat(names).join());
}).listen(3000);
