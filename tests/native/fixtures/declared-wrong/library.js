export function text(json) {
  return JSON.parse(json);
}
export const list = text;
export const holes = () => {
  const all = JSON.parse('["a","b","c"]');
  delete all[1];
  return all;
};
