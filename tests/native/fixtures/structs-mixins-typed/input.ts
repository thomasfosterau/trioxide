// Classes that functions make of the class they are given, all of them structs.
import { Moving, type Constructor } from "./moving.js";

const START = 100;
function Living<B extends Constructor>(Base: B) {
  return class extends Base {
    health = START;
    hurt(amount: number): boolean {
      this.health -= amount;
      return this.health > 0;
    }
  };
}
const Named = <B extends Constructor>(Base: B) =>
  class Named extends Base {
    name = "none";
    rename(name: string) {
      this.name = name;
      return this;
    }
  };

class Entity {
  constructor(readonly id: number = 1) {}
}
class Player extends Living(Moving(Named(Entity))) {
  describe() {
    return `${this.id} ${this.name} ${this.x} ${this.y} ${this.health}`;
  }
}
class Rock extends Moving(Entity) {}

export function main() {
  const player = new Player(7);
  player.rename("ann").move(1, 2);
  player.move(3, 4);
  console.log(player.hurt(60), player.hurt(60), player.describe());
  const rock = new Rock();
  rock.move(5, 5);
  console.log(rock.x, rock.id, rock instanceof Entity, (rock as object) instanceof Player);
}
