export default 'default';
export class Late {
  get name() {
    return inner();
  }
}
const inner = () => 'inner';
export { inner as 'a name' };
export * from './plain.js';
