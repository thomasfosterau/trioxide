// Only uses some of what its packages export.
import { Shapes, plain } from 'barrel';
import * as everything from 'barrel/listed';
import { renamed } from 'marked';

console.log(Shapes.area({ width: 2, height: 3 }), Shapes.Square.of(4).area(), plain());
console.log(Object.keys(everything), everything.default, new everything.Late().name);
console.log(renamed(), globalThis.marks);
