// The DOM and the browser's history for an app compiled by `trioxide svelte`. The app is in the
// WASM module; this file is the same for every app.

const marker = document.getElementById("app");
const nodes = [marker.parentElement];
marker.remove();
const free = [];
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
const encoder = new TextEncoder();
let app;
let event;
let bytes;
let link;

const string = (at, length) =>
  decoder.decode(new Uint8Array(app.memory.buffer, at >>> 0, length));

function add(node) {
  const index = free.pop() ?? nodes.length;
  nodes[index] = node;
  return index;
}

/** The siblings from `first` to `last`. */
function range(first, last) {
  const range = document.createRange();
  range.setStartBefore(nodes[first]);
  range.setEndAfter(nodes[last]);
  return range;
}

/** Runs a function of the app. After an exception its state can't be relied on: it stops. */
function call(name, ...args) {
  if (!app) return 0;
  try {
    return app[name](...args);
  } catch (error) {
    app = undefined;
    throw error;
  }
}

/** Whether an element has a property of its own kind that can be set. */
function hasSetter(element, name) {
  let prototype = Object.getPrototypeOf(element);
  for (; prototype !== Element.prototype; prototype = Object.getPrototypeOf(prototype)) {
    const property = Object.getOwnPropertyDescriptor(prototype, name);
    if (property) return property.set !== undefined;
  }
  return false;
}

const strings = [
  () => location.pathname,
  () => event.key ?? "",
  (node) => nodes[node].value,
  () => link,
];

const properties = {
  formnovalidate: "formNoValidate",
  novalidate: "noValidate",
  playsinline: "playsInline",
  readonly: "readOnly",
};

const ui = {
  element: (name, length) => add(document.createElement(string(name, length))),
  text: (value, length) => add(document.createTextNode(string(value, length))),
  set_text(node, value, length) {
    nodes[node].data = string(value, length);
  },
  set_attribute(node, name, nameLength, value, length) {
    nodes[node].setAttribute(string(name, nameLength), string(value, length));
  },
  remove_attribute(node, name, length) {
    nodes[node].removeAttribute(string(name, length));
  },
  set_property(node, name, length, value) {
    name = string(name, length);
    nodes[node][properties[name] ?? name] = value !== 0;
  },
  set_scalar(node, name, length, value, isBoolean) {
    name = string(name, length);
    if (isBoolean) value = value !== 0;
    if (hasSetter(nodes[node], name)) nodes[node][name] = value;
    else nodes[node].setAttribute(name, value);
  },
  set_value(node, value, length) {
    value = string(value, length);
    if (nodes[node].value !== value) nodes[node].value = value;
  },
  insert(parent, node, before) {
    nodes[parent].insertBefore(nodes[node], nodes[before >>> 0] ?? null);
  },
  remove_range(first, last) {
    range(first, last).deleteContents();
  },
  move_range(first, last, before) {
    if (nodes[last].nextSibling === nodes[before]) return;
    nodes[before].parentNode.insertBefore(range(first, last).extractContents(), nodes[before]);
  },
  release(node) {
    nodes[node] = undefined;
    free.push(node);
  },
  listen(node, name, length, handler) {
    nodes[node].addEventListener(string(name, length), (current) => {
      const outer = event;
      event = current;
      try {
        call("dispatch", handler);
      } finally {
        event = outer;
      }
    });
  },
  checked: (node) => Number(nodes[node].checked),
  prevent_default: () => event.preventDefault(),
  title(value, length) {
    document.title = string(value, length);
  },
  log: (value, length) => console.log(string(value, length)),
  throw(value, length) {
    throw new Error(string(value, length));
  },
  string(which, node) {
    bytes = encoder.encode(strings[which](node));
    return bytes.length;
  },
  take(to) {
    new Uint8Array(app.memory.buffer, to >>> 0, bytes.length).set(bytes);
  },
};

/** SvelteKit's default: paths have no trailing slash. */
function normalise() {
  const path = location.pathname.replace(/(?<=.)\/+$/, "");
  if (path !== location.pathname) history.replaceState(history.state, "", path + location.search + location.hash);
}

/** Shows the page at the current location; as in SvelteKit, focus starts anew and its title is read out. */
function navigate() {
  call("navigate");
  const { body } = document;
  const tabindex = body.getAttribute("tabindex");
  body.tabIndex = -1;
  body.focus({ preventScroll: true, focusVisible: false });
  if (tabindex === null) body.removeAttribute("tabindex");
  else body.setAttribute("tabindex", tabindex);
  announcer.textContent = document.title || "untitled page";
}

const announcer = document.createElement("div");
announcer.id = "svelte-announcer";
announcer.ariaLive = "assertive";
announcer.ariaAtomic = "true";
announcer.style =
  "position: absolute; left: 0; top: 0; clip: rect(0 0 0 0); clip-path: inset(50%); overflow: hidden; white-space: nowrap; width: 1px; height: 1px";

document.addEventListener("click", (click) => {
  if (click.button || click.metaKey || click.ctrlKey || click.shiftKey || click.altKey) return;
  const anchor = click.composedPath().find((node) => node instanceof HTMLAnchorElement);
  if (click.defaultPrevented || !anchor?.href || anchor.download) return;
  if (anchor.target && anchor.target !== "_self") return;
  const url = new URL(anchor.href);
  if (url.origin !== location.origin) return;
  if (url.hash && url.pathname === location.pathname && url.search === location.search) return;
  link = url.pathname;
  if (!call("matches")) return;
  click.preventDefault();
  if (url.href !== location.href) history.pushState(null, "", url);
  normalise();
  navigate();
  scrollTo(0, 0);
});

addEventListener("popstate", navigate);

const { instance } = await WebAssembly.instantiateStreaming(
  fetch(new URL("app.wasm", import.meta.url)),
  { ui },
);
app = instance.exports;
normalise();
call("start");
nodes[0].append(announcer);
