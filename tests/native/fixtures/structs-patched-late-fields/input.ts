// A field that an instance doesn't have yet, which code that doesn't know the class defines.
class Late {
  own = 1;
  declare time: number;
  set(time: number): number {
    this.time = time;
    return this.time;
  }
}
export function main(): void {
  const define: string = ['define', 'Property'].join('');
  const late = new Late();
  const seen: any = late;
  const attributes = { writable: true, enumerable: true, configurable: true };
  (Object as any)[define](seen, 'time', { value: 4, ...attributes });
  console.log(late.time, Object.keys(seen), seen);
  (Object as any)[define](seen, 'added', { value: 5, ...attributes });
  console.log(late.set(6), JSON.stringify(seen));
}
