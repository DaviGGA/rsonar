import { used, helper } from './library'; // helper: import nao usado
import { fromBarrel } from './barrel';
import * as tools from './tools';

const forgotten = 1; // variavel nao usada

function orphan(): void { // funcao nao referenciada
  orphan();
}

class Relic {} // classe nao utilizada

export function main(): number {
  if (used() > 1) {
    return tools.first();
  }
  return fromBarrel;
  console.log('nunca'); // inacessivel
}