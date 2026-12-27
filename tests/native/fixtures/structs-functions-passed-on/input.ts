// A renderer without types, whose methods pass callbacks on to each other. Only code that knows
// nothing of the class calls the pages, so what these pass is only typed once it is known that
// such code can call the methods.

class Renderer {
  out: any[] = [];
  parent: any;
  type = "body";

  constructor(parent?: any) {
    this.parent = parent;
  }

  push(content: any) {
    if (typeof content === "function") this.child((renderer: any) => renderer.push(content()));
    else this.out.push(content);
  }

  child(fn: any) {
    const child = new Renderer(this);
    child.type = this.type;
    this.out.push(child);
    const result = within(() => fn(child));
    if (result instanceof Promise) result.catch(() => {});
    return result;
  }

  block(fn: any) {
    this.out.push("[");
    this.child(fn);
    this.out.push("]");
  }

  component(fn: any, name?: any) {
    this.child((renderer: any) => {
      renderer.out.push(`<${name ?? "component"}>`);
      return fn(renderer);
    });
  }

  head(fn: any) {
    const head = new Renderer(this);
    head.type = "head";
    this.out.push(head);
    head.child(fn);
  }

  // One of the functions that go to `child` is in a variable that is assigned again.
  when(conditions: any[], fn: any) {
    let callback = fn;
    if (conditions.length > 0) {
      callback = (renderer: any) => {
        renderer.push(conditions.join());
        return fn(renderer);
      };
    }
    this.child(callback);
  }

  // Another one is kept where any value can be.
  keep(fn: any) {
    const wrapped = (renderer: any) => fn(renderer);
    kept.push(wrapped);
    this.child(wrapped);
    return wrapped;
  }

  collect(type: any): any {
    const own = (it: any) => (it instanceof Renderer ? it.collect(type) : this.type === type ? it : "");
    return this.out.map(own).join("");
  }

  page(name: any, props: any) {
    return pages[name](this, props);
  }
}

// Has methods with the same names, which do something else with what they get.
class Registry {
  names: any[] = [];

  child(name: any) {
    this.names.push(typeof name === "function" ? name.length : name);
    return this;
  }

  component(name: any) {
    return this.child(name).child(`${name}`.length > 0);
  }
}

// Only its own methods give functions a sheet, and nothing known calls the first of those.
class Sheet {
  parts: any[] = [];
  level: any;

  constructor(level: any) {
    this.level = level;
  }

  summary(props: any) {
    Summary(this, props);
  }

  write(text: any) {
    this.parts.push(text);
  }

  nested(fn: any) {
    const nested = new Sheet(this.level + 1);
    this.parts.push(nested);
    return fn(nested);
  }

  section(fn: any, name: any) {
    this.nested((sheet: any) => {
      sheet.write(`${name}${sheet.level}(`);
      fn(sheet);
      sheet.write(")");
    });
  }

  // Any value goes to the variable, but that doesn't concern the functions of other callers.
  marked(mark: any, fn: any) {
    let write = fn;
    if (mark) {
      write = (sheet: any) => {
        sheet.write(mark);
        return fn(sheet);
      };
    }
    return this.nested(write);
  }

  text(): any {
    return this.parts.map((it: any) => (it instanceof Sheet ? it.text() : it)).join("");
  }
}

function foot(sheet: any, fn: any) {
  sheet.nested((sheet: any) => {
    sheet.write("foot ");
    sheet.nested(fn);
  });
}

function Total(sheet: any, props: any) {
  sheet.section((sheet: any) => {
    sheet.write(props.items.reduce((sum: any, item: any) => sum + item, 0));
  }, "total");
}

function Summary(sheet: any, props: any) {
  sheet.section((sheet: any) => {
    Total(sheet, { items: props.items });
    foot(sheet, (sheet: any) => {
      sheet.section((sheet: any) => sheet.write(props.title), "title");
    });
  }, "summary");
}

const kept: any[] = [];
let depth = 0;

function within(work: any) {
  depth++;
  try {
    return work();
  } finally {
    depth--;
  }
}

function head(hash: any, renderer: any, fn: any) {
  renderer.head((renderer: any) => {
    renderer.push(`<!--${hash}-->`);
    renderer.child(fn);
  });
}

function each(renderer: any, items: any, fn: any) {
  for (const [index, item] of items.entries()) renderer.block((own: any) => fn(own, item, index));
}

function Row(renderer: any, props: any) {
  renderer.component((renderer: any) => {
    renderer.push(`<li>${props.item}:${depth}</li>`);
  }, "row");
}

function List(renderer: any, props: any) {
  renderer.component((renderer: any) => {
    head("list", renderer, (renderer: any) => {
      renderer.push(() => `<title>${props.items.length}</title>`);
    });
    each(renderer, props.items, (renderer: any, item: any, index: any) => {
      renderer.push(index);
      Row(renderer, { item });
    });
  });
}

function Conditional(renderer: any, props: any) {
  renderer.when([], (renderer: any) => renderer.push("always"));
  renderer.when(props.conditions, (renderer: any) => renderer.push("sometimes"));
  const wrapped = renderer.keep((renderer: any) => renderer.push("kept"));
  renderer.push(String(kept.at(-1) === wrapped));
  wrapped(renderer);
}

function Outside(renderer: any, props: any) {
  renderer.child(props.fn);
  renderer.block(props.fn);
  renderer.component(props.fn, props.name);
  head("outside", renderer, props.fn);
}

// Nothing calls this, or the methods that it calls.
function Unused(renderer: any) {
  renderer.never((renderer: any) => renderer.push("never"));
  renderer.child(renderer.never);
}

const pages: any = { List, Conditional, Outside, Unused, Sheet: new Sheet(0) };
const SHEET: any = ["She", "et"].join("");

function render(name: any, props: any) {
  const renderer = new Renderer();
  try {
    renderer.page(name, props);
  } catch (error: any) {
    console.log(error.name);
  }
  console.log(name, "|", renderer.collect("head"), "|", renderer.collect("body"));
}

export async function main() {
  render("List", { items: ["a", "b"] });
  render("List", { items: [] });
  render("Conditional", { conditions: [1, 2] });
  render("Outside", { fn: (it: any) => it.push(it.type) });
  render("Outside", {
    fn(this: any, ...all: any[]) {
      all[0].push(`${all.length} ${this === undefined}`);
    },
    name: "named",
  });
  render("Outside", { fn: async (it: any) => it.push(await "too late") });
  for (const fn of [undefined, null, 1, {}, Registry]) render("Outside", { fn });
  render("Unused", {});

  for (const items of [[], [1, 2, 3]]) pages[SHEET].summary({ title: "Sums", items });
  pages[SHEET].section((sheet: any) => sheet.write(sheet.level), "other");
  for (const mark of ["*", undefined]) {
    console.log(pages[SHEET].marked(mark, (sheet: any) => sheet.level));
  }
  console.log(pages[SHEET].text());

  const registry: any = new Registry();
  registry.child("one").component("two").child((a: any, b: any) => [a, b]);
  console.log(registry.names.join());

  // What is kept still works once the program is done with the renderer.
  const late: any = new Renderer();
  for (const fn of kept) fn(late);
  console.log(late.collect("body"), kept.length);

  // Something that isn't a renderer takes the same functions.
  const other = { type: "body", push: (text: any) => console.log("other", text) };
  for (const fn of kept) fn(other);

  // An own property takes the place of a method.
  const changed: any = new Renderer();
  changed.block = (fn: any) => fn({ push: (text: any) => console.log("changed", text) });
  each(changed, ["x"], (renderer: any, item: any) => renderer.push(item));
}
