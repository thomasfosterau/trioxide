// Declared functions given to methods of lists, and to other functions.

import { area, grow, later, type Shape } from "./shapes.js";

interface State {
    count: number;
    names: string[];
}

type Action = { type: "add"; name: string } | { type: "count"; by?: number } | { type: "reset" };

type Listener = (state: State) => void;

function createStore(reduce: (state: State, action: Action) => State, start: State) {
    let state = start;
    const listeners = new Set<Listener>();
    return {
        get: () => state,
        dispatch(action: Action) {
            state = reduce(state, action);
            listeners.forEach((it) => it(state));
        },
        subscribe(listener: Listener) {
            listeners.add(listener);
            return () => listeners.delete(listener);
        },
    };
}

const store = createStore(reducer, { count: 0, names: [] });

function reducer(state: State, action: Action): State {
    switch (action.type) {
        case "add":
            return { ...state, names: [...state.names, action.name] };
        case "count":
            return { ...state, count: state.count + (action.by ?? 1) };
        case "reset":
            return { count: 0, names: [] };
    }
}

function report(state: State) {
    console.log(state.count, state.names.join());
}

function pair(value: string, index: number, all: string[]): string {
    return `${value}${index}/${all.length}`;
}

function withDefault(value: number, times = 10): number {
    return value * times;
}

function count(...all: unknown[]): number {
    return all.length;
}

function passed(): number {
    // eslint-disable-next-line prefer-rest-params
    return arguments.length;
}

function isText(value: string | number): value is string {
    return typeof value === "string";
}

function byLength(a: string, b: string): number {
    return a.length - b.length;
}

const half = (value: number): number => value / 2;

/** Its `map` can tell functions apart. */
class Handlers {
    private known = new Map<(text: string) => string, number>();

    flatMap(handler: (text: string) => string): number {
        const times = (this.known.get(handler) ?? 0) + 1;
        this.known.set(handler, times);
        return times;
    }
}

function upper(text: string): string {
    return text.toUpperCase();
}

function twice(run: (value: number) => number, value: number): number {
    return run(run(value));
}

function named(depth: number): string {
    function inner(value: number): string {
        return depth > 0 ? named(depth - 1) + value : String(value);
    }
    return [depth, depth + 1].map(inner).join("-");
}

function triple(value: number): number {
    return value * 3;
}

function labels(run: Function): string {
    return `${run.name} ${run.length}`;
}

export async function main() {
    const stop = store.subscribe(report);
    store.dispatch({ type: "add", name: "Ada" });
    store.dispatch({ type: "count" });
    store.dispatch({ type: "count", by: 4 });
    console.log(stop(), stop());
    store.dispatch({ type: "reset" });
    console.log(store.get());

    const shapes: Shape[] = [
        { kind: "circle", radius: 2 },
        { kind: "group", items: [{ kind: "square", side: 3 }, { kind: "circle", radius: 1 }] },
    ];
    console.log(shapes.map(area), shapes.map(grow).map(area));
    console.log(await Promise.all(shapes.map(later)));

    const words = ["three", "a", "to"];
    console.log(words.map(pair), [...words].sort(byLength), words.map(upper).join());
    console.log([1, 2, 3].map(withDefault), [1, 2].map(count), [1, 2].map(passed), [1, 3].map(half));
    console.log(["a", 1, "b"].filter(isText).map(upper));
    console.log(["1", "2", "3"].map(Number.parseInt), ["1", "2"].map(Number));
    console.log(new Handlers().flatMap(upper), ["x"].flatMap(upper));
    const handlers = new Handlers();
    console.log(handlers.flatMap(upper), handlers.flatMap(upper), handlers.flatMap((it) => it));
    console.log(twice(triple, 2), named(2), labels(triple), triple === triple);
}
