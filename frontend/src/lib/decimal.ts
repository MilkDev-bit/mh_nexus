// Aritmética decimal exacta sobre cadenas (BigInt escalado). Nunca usa
// number para dinero: los importes llegan y salen como cadenas.

const RE = /^-?\d+(\.\d+)?$/;

export const DECIMAL_RE = /^\d{1,14}(\.\d{1,6})?$/;

interface Dec {
  n: bigint;
  scale: number;
}

function parse(s: string): Dec {
  const t = s.trim();
  if (!RE.test(t)) throw new Error(`decimal inválido: ${s}`);
  const neg = t.startsWith('-');
  const [i = '0', f = ''] = (neg ? t.slice(1) : t).split('.');
  const n = BigInt(i + f) * (neg ? -1n : 1n);
  return { n, scale: f.length };
}

function rescale(d: Dec, scale: number): bigint {
  return d.n * 10n ** BigInt(scale - d.scale);
}

function toStr(n: bigint, scale: number): string {
  const neg = n < 0n;
  const abs = (neg ? -n : n).toString().padStart(scale + 1, '0');
  const i = abs.slice(0, abs.length - scale);
  const f = scale > 0 ? `.${abs.slice(abs.length - scale)}` : '';
  return `${neg ? '-' : ''}${i}${f}`;
}

export function mul(a: string, b: string): string {
  const x = parse(a);
  const y = parse(b);
  return toStr(x.n * y.n, x.scale + y.scale);
}

export function add(a: string, b: string): string {
  const x = parse(a);
  const y = parse(b);
  const s = Math.max(x.scale, y.scale);
  return toStr(rescale(x, s) + rescale(y, s), s);
}

export function sub(a: string, b: string): string {
  return add(a, b.trim().startsWith('-') ? b.trim().slice(1) : `-${b.trim()}`);
}

export function isPositive(a: string): boolean {
  return parse(a).n > 0n;
}

export function sum(values: readonly string[]): string {
  return values.reduce((acc, v) => add(acc, v), '0');
}

/** Redondeo a `dp` decimales, mitad lejos de cero. */
export function round(a: string, dp = 2): string {
  const x = parse(a);
  if (x.scale <= dp) return toStr(rescale(x, dp), dp);
  const div = 10n ** BigInt(x.scale - dp);
  const neg = x.n < 0n;
  const abs = neg ? -x.n : x.n;
  let q = abs / div;
  if ((abs % div) * 2n >= div) q += 1n;
  return toStr(neg ? -q : q, dp);
}

export function isNegative(a: string): boolean {
  return parse(a).n < 0n;
}

/** 1234567.5 → "1,234,567.50" (es-MX), sin pasar por number. */
export function formatAmount(a: string, dp = 2): string {
  const r = round(a, dp);
  const neg = r.startsWith('-');
  const [i = '0', f] = (neg ? r.slice(1) : r).split('.');
  const grouped = i.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
  return `${neg ? '-' : ''}${grouped}${f ? `.${f}` : ''}`;
}

/** Cantidad sin ceros sobrantes: "12.500000" → "12.5". */
export function formatQty(a: string): string {
  const r = round(a, 6);
  return r.includes('.') ? r.replace(/\.?0+$/, '') : r;
}

/** -1, 0 o 1 según a < b, a = b, a > b. */
export function cmp(a: string, b: string): number {
  const d = parse(sub(a, b)).n;
  return d < 0n ? -1 : d > 0n ? 1 : 0;
}
