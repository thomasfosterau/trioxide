/** Types the whole-program analysis proves: Rust numbers instead of `js::Value`s. */

class Account {
  // Keeps it from being a struct.
  static kind = "account";
  balance = 0;
  open = true;
  owner: string;
  count: number | undefined;
  constructor(owner: string) {
    this.owner = owner;
  }
  deposit(amount: number): number {
    this.balance += amount * 2;
    if (this.open && this.balance > 100) this.balance--;
    return this.balance++;
  }
  visit(): void {
    // Not a number at first, so this stays `ToNumeric`.
    this.count!++;
  }
}

const accounts = [new Account("a"), new Account("b")];
for (const account of accounts) {
  for (let turn = 0; turn < accounts.length; turn++) account.deposit(turn);
  account.visit();
}
// The declared type is wrong here, and isn't trusted.
const lied = JSON.parse("\"1\"") as number;
console.log(accounts[0].balance + 1, lied + 1, accounts[0].count);
