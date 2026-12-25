import { Counter } from './counter.js';

export class Money {
  static readonly ZERO = new Money(0, 'AUD');
  static get rate(): number {
    return 1;
  }
  private constructor(
    readonly amount: number,
    readonly currency: string,
  ) {
    Counter.next();
  }
  static of(amount: number, currency = 'AUD'): Money {
    return new Money(amount, currency);
  }
  static get count(): number {
    return Counter.count;
  }
  plus(other: Money): Money {
    return Money.of(this.amount + other.amount, this.currency);
  }
  show(): string {
    return `${this.amount} ${this.currency}`;
  }
}
