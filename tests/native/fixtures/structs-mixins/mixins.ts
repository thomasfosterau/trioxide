type Constructor<T = object> = new (...args: any[]) => T;

let made = 0;
// It uses a variable of this module.
export function Counted<B extends Constructor>(Base: B) {
  return class extends Base {
    readonly number = ++made;
  };
}
export const Tagged = <B extends Constructor<{ label(): string }>>(Base: B) => {
  return class extends Base {
    tag = "t";
    override label() {
      return `${this.tag}(${super.label()})`;
    }
  };
};
