export function formatCompactTokens(count: number): string {
  if (!Number.isFinite(count) || count <= 0) return "0";
  const rounded = Math.round(count);
  if (rounded < 1000) return String(rounded);
  if (rounded < 1_000_000) {
    const k = rounded / 1000;
    return `${k >= 100 ? Math.round(k) : Number(k.toFixed(1))}k`;
  }
  const m = rounded / 1_000_000;
  return `${m >= 100 ? Math.round(m) : Number(m.toFixed(2))}M`;
}

export function formatExactTokens(count: number): string {
  if (!Number.isFinite(count) || count <= 0) return "0";
  return Math.round(count).toLocaleString();
}
