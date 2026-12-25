// Properties that only hold a few literals, which compiled programs keep as small numbers.

import { type Shape, area, square } from "./shapes.js";

type Level = "low" | "high" | "é";

class Task {
  state: "new" | "running" | "done" = "new";
  previous?: string;
  level: Level;

  constructor(readonly id: number, urgent: boolean) {
    this.level = urgent ? "high" : "low";
  }

  advance(): string {
    this.previous = this.state;
    this.state = this.state === "new" ? "running" : "done";
    return `${this.id}: ${this.previous} to ${this.state}`;
  }
}

class Loud {
  mode: "on" | "off" | undefined;
  toggle(): void {
    this.mode = this.mode === "on" ? "off" : "on";
  }
}

const COSTS: Record<string, number> = { circle: 3, square: 4, group: 5 };

function describe(kind: string): string {
  return kind.toUpperCase() + kind.length;
}

type Event = { type: "open"; at: number } | { type: "close"; at: number; reason: string };

function latest(events: Event[], type: Event["type"]): number {
  let found = -1;
  for (const event of events) if (event.type === type) found = event.at;
  return found;
}

function fallThrough(event: Event): string[] {
  const seen: string[] = [];
  switch (event.type) {
    case "close":
      seen.push("close");
    case "open":
      seen.push("open");
      break;
    default:
      seen.push("never");
  }
  return seen;
}

export function main(): void {
  const shapes: Shape[] = [
    { kind: "circle", radius: 2 },
    square(3),
    { kind: "group", of: [square(1), square(2)], name: "pair" },
  ];
  for (const shape of shapes) {
    console.log(shape.kind, area(shape), describe(shape.kind), COSTS[shape.kind], `<${shape.kind}>`);
    console.log(shape.kind === "circle", shape.kind !== "square", (shape.kind as string) === "triangle");
    console.log(shape.kind < "d", typeof shape.kind, shape.kind[0], shape.kind + "!");
  }
  console.log(shapes[0].kind === shapes[1].kind, shapes[1].kind === square(5).kind);
  console.log(shapes.map((it) => it.kind).join(), shapes.filter((it) => it.kind === "group").length);
  console.log(shapes[7]?.kind === "circle", shapes[0]?.kind === "circle", shapes[7]?.kind);
  const { kind } = shapes[2];
  console.log(kind, kind === "group");

  const task = new Task(1, true);
  console.log(task.state, task.previous, task.level);
  console.log(task.advance(), task.advance(), task.previous === "running", task.level === "high");
  task.level = "é";
  console.log(task.level, task.level === "é", new Task(2, false).level);

  const loud = new Loud();
  console.log(loud.mode, loud.mode === undefined, loud.mode ?? "unset", loud.mode === "on");
  loud.toggle();
  console.log(loud.mode, loud.mode ? "set" : "not set");
  loud.toggle();
  console.log(loud.mode);

  const events: Event[] = [
    { type: "open", at: 1 },
    { type: "close", at: 2, reason: "end" },
    { type: "open", at: 3 },
  ];
  console.log(latest(events, "open"), latest(events, "close"));
  console.log(events.map(fallThrough));
  const copy = { ...events[1], at: 9 };
  console.log(copy.type, copy.at, copy.type === "close", JSON.stringify(events));
  const counts = new Map<string, number>();
  for (const { type } of events) counts.set(type, (counts.get(type) ?? 0) + 1);
  console.log([...counts]);
}
