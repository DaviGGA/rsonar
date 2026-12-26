import { Money, round } from './money';
import { Logger } from 'some-logger';

// LCOM4 = 1: todos os metodos passam por `balance`.
// CBO = 2: Money e Logger. `round` vem de ./money, que ja conta por Money.
export class Account {
  private balance = new Money(0);

  constructor(private readonly logger: Logger) {}

  deposit(value: Money): void {
    this.balance = new Money(round(this.balance.cents + value.cents));
    this.log('deposit');
  }

  withdraw(value: Money): void {
    this.balance = new Money(this.balance.cents - value.cents);
    this.log('withdraw');
  }

  private log(action: string): void {
    this.logger.info(action, this.balance.cents);
  }
}