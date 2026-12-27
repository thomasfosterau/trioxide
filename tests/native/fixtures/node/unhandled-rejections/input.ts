// What the program hears of promises that are rejected without a handler, also of several at once,
// and of those that get one later.
import process from 'node:process';

async function fail(name: string): Promise<number> { await null; throw new Error(name); }
async function early(name: string): Promise<number> { throw new Error(name); }
async function one() { return 1; }
const sleep = () => new Promise<void>((done) => setTimeout(done, 2));
async function late() {
  const a = fail('a');
  const b = early('b');
  await sleep();
  try { await a; } catch (error) { console.log('caught', (error as Error).message); }
  await sleep();
  try { await Promise.all([b, one()]); } catch (error) { console.log('caught', (error as Error).message); }
}
async function never() {
  const a = fail('c');
  const b = one();
  if (await b === 2) await a;
  await sleep();
}
async function twice() {
  const a = one();
  const [x, y] = await Promise.all([a, a]);
  return x + y;
}
async function inTime() {
  const a = early('d');
  const b = one();
  await b;
  try { await a; } catch { console.log('in time'); }
}

export async function main() {
  const unhandled = (error: unknown) => console.log('unhandled', (error as Error).message);
  const handled = () => console.log('handled after all');
  process.on('unhandledRejection', unhandled);
  process.on('rejectionHandled', handled);
  await late();
  await never();
  console.log(await twice());
  await inTime();
  const objects = [Promise.reject(new Error('e')), Promise.reject(new Error('f'))];
  await sleep();
  objects[1].catch(() => console.log('caught f'));
  await sleep();
  process.off('unhandledRejection', unhandled);
  process.off('rejectionHandled', handled);
}
