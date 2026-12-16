export function Tile({ label, value, sub, testId, negative }: { label: string; value: string; sub?: string; testId?: string; negative?: boolean }) {
  return (
    <div className="tile" data-testid={testId}>
      <div className="label">{label}</div>
      <div className={`value${negative ? ' negative' : ''}`}>{value}</div>
      {sub && <div className="sub">{sub}</div>}
    </div>
  );
}
