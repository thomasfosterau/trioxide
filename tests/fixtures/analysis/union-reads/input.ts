// Properties of what is sometimes an object and sometimes a primitive value.
function piece(it: any) {
  return it.piece;
}

function length(it: any) {
  return it.length;
}

export function main() {
  console.log(piece({ piece: 'knight' }), piece('four'), piece(5));
  console.log(length({ length: 1 }), length('four'));
}
