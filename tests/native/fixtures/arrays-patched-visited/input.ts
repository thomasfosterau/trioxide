// Array methods that the program replaces, which get the function that a call passes as an object.

const parsed = (text: string): any => JSON.parse(text);

const uses = (): unknown[] => {
  const factor = parsed("2");
  const items = parsed("[1, 2]");
  return [
    items.map((item: any) => item * factor),
    items.some((item: any) => item === factor),
    items.reduce((sum: any, item: any) => sum + item * factor, 0),
  ];
};

export function main(): unknown[] {
  const prototype: any = Array.prototype;
  const { map, some } = prototype;
  const kept: any[] = [];
  const results: unknown[] = [uses()];
  prototype.map = function (visit: any) {
    kept.push(visit);
    return ["patched", map.call(this, visit)];
  };
  results.push(uses());
  prototype.map = map;
  results.push(uses(), kept.length, kept[0](4));
  Object.defineProperty(prototype, 1, { value: "inherited", configurable: true });
  const holes: any = [0, , 2];
  results.push(holes.map((item: any) => `${item}`), holes.some((item: any) => item === "inherited"));
  delete prototype[1];
  delete prototype.some;
  try {
    uses();
  } catch (error) {
    results.push(String(error));
  }
  prototype.some = some;
  results.push(uses());
  return results;
}
