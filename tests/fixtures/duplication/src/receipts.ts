type Item = { active: boolean; price: number; quantity: number; tags: string[]; owner: { name: string } };

// A copia de totalInvoices com outros nomes, outra formatacao e outros literais.
export function totalReceipts(items: Item[]): Map<string, number> {
  const sums = new Map<string, number>();

  for (const item of items) {
    if (!item.active || item.price <= 10) { continue }
    const factor = item.tags.includes("sale")
      ? 0.8
      : 1
    const value = item.price * item.quantity * factor
    const previous = sums.get(item.owner.name) ?? 0
    /* arredonda para centavos */
    sums.set(item.owner.name, previous + Math.round(value * 100) / 100)
  }
  return sums
}