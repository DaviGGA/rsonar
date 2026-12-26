interface Entry { active: boolean; price: number; quantity: number; tags: string[]; owner: { name: string } }

export function totalInvoices(entries: Entry[]): Map<string, number> {
  const totals = new Map<string, number>();
  for (const entry of entries) {
    if (!entry.active || entry.price <= 0) {
      continue;
    }
    const discount = entry.tags.includes('promo') ? 0.9 : 1;
    const amount = entry.price * entry.quantity * discount;
    const current = totals.get(entry.owner.name) ?? 0;
    totals.set(entry.owner.name, current + Math.round(amount * 100) / 100);
  }
  return totals;
}