// LCOM4 = 3: {hit, hits} por `counter`, {add, names} por `items` e {slug} sozinho.
// CBO = 0: so usa a si mesma e o que a linguagem oferece.
export class Utilities {
  private counter = 0;
  private items = new Set<string>();

  hit(): void {
    this.counter += 1;
  }

  get hits(): number {
    return this.counter;
  }

  add(name: string): void {
    this.items.add(name);
  }

  names = () => [...this.items];

  slug(text: string): string {
    return text.toLowerCase().replaceAll(' ', '-');
  }
}