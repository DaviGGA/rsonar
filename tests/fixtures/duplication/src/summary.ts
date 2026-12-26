export function summarize(totals: Map<string, number>): string {
  const lines: string[] = [];
  for (const [owner, total] of [...totals].sort((a, b) => b[1] - a[1])) {
    lines.push(`${owner}: ${total.toFixed(2)}`);
  }
  return lines.length > 0 ? lines.join('\n') : '(vazio)';
}