import { formatAmount, isNegative } from '../lib/decimal';

export function Money({ value, currency }: { value: string | null; currency?: string }) {
  if (value === null) return <span className="muted" title="Sin permiso para ver costos">—</span>;
  return (
    <span className={`num${isNegative(value) ? ' negative' : ''}`}>
      {formatAmount(value)}
      {currency ? ` ${currency}` : ''}
    </span>
  );
}
