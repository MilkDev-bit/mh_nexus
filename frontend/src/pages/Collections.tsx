import { useMemo, useState } from 'react';
import { Link } from 'react-router';
import { download, errorMessage } from '../api/client';
import { useCan, useInvoicingCatalogs, useOpenInvoices, usePaymentMutations, usePayments } from '../api/hooks';
import type { InvoicingCatalogs, InvoiceSummary, Payment, RepStatus } from '../api/schemas';
import { Money } from '../components/Money';
import { Tile } from '../components/Tile';
import { DECIMAL_RE, cmp, formatAmount, isPositive, sum } from '../lib/decimal';
import { PacBanner, folioOf, when } from './Invoicing';

const REP: Record<RepStatus, string> = {
  no_aplica: 'No aplica (PUE)',
  pendiente: 'REP pendiente',
  vencido: 'REP vencido',
  timbrado: 'REP timbrado',
  cancelado: 'REP cancelado',
};

/** `datetime-local` en hora de la Ciudad de México (UTC−6) → ISO UTC. */
const toUtc = (local: string) => new Date(`${local}:00-06:00`).toISOString();
const nowLocal = () => new Date(Date.now() - 6 * 3600 * 1000).toISOString().slice(0, 16);
const day = (iso: string) => new Date(`${iso}T12:00:00-06:00`).toLocaleDateString('es-MX', { dateStyle: 'medium', timeZone: 'America/Mexico_City' });

function NewPaymentForm({ open, cat, onDone }: { open: InvoiceSummary[]; cat: InvoicingCatalogs; onDone: (m: string) => void }) {
  const { create } = usePaymentMutations();
  const customers = useMemo(() => {
    const m = new Map<string, string>();
    for (const i of open) m.set(i.customer_id, i.receptor_nombre);
    return [...m.entries()];
  }, [open]);
  const [customer, setCustomer] = useState(customers[0]?.[0] ?? '');
  const [paidAt, setPaidAt] = useState(nowLocal);
  const [forma, setForma] = useState('03');
  const [reference, setReference] = useState('');
  const [amounts, setAmounts] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const invoices = open.filter((i) => i.customer_id === customer && i.currency_id === 'MXN');
  const rows = invoices
    .map((i) => ({ i, v: (amounts[i.id] ?? '').trim() }))
    .filter((r) => r.v !== '');
  const problems = rows.flatMap(({ i, v }) =>
    !DECIMAL_RE.test(v) || !isPositive(v)
      ? [`${folioOf(i)}: importe inválido`]
      : cmp(v, i.saldo) > 0
        ? [`${folioOf(i)}: excede el saldo ${formatAmount(i.saldo)}`]
        : [],
  );
  const total = problems.length ? '0' : sum(rows.map((r) => r.v));
  if (customers.length === 0) return <p className="muted">No hay facturas timbradas con saldo por cobrar.</p>;
  return (
    <form
      className="card form-grid"
      aria-label="Registrar cobro"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (problems.length || rows.length === 0) return;
        setError(null);
        create.mutate(
          {
            customer_id: customer,
            paid_at: toUtc(paidAt),
            forma_pago: forma,
            amount: total,
            reference: reference.trim() || undefined,
            allocations: rows.map((r) => ({ invoice_id: r.i.id, amount: r.v })),
          },
          {
            // El formulario se vuelve a montar con los saldos nuevos: el aviso vive en el padre.
            onSuccess: (p) =>
              onDone(p.rep_required ? `Cobro registrado. Emite el REP antes del ${day(p.rep_due_on)}.` : 'Cobro registrado.'),
            onError: (err) => setError(errorMessage(err)),
          },
        );
      }}
    >
      <h2>Registrar cobro</h2>
      <label>
        Cliente
        <select value={customer} onChange={(e) => { setCustomer(e.target.value); setAmounts({}); }}>
          {customers.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
        </select>
      </label>
      <label>
        Fecha y hora del pago (hora del centro)
        <input type="datetime-local" value={paidAt} onChange={(e) => setPaidAt(e.target.value)} />
      </label>
      <label>
        Forma de pago
        <select value={forma} onChange={(e) => setForma(e.target.value)}>
          {cat.formas_pago.filter((f) => f.code !== '99').map((f) => <option key={f.code} value={f.code}>{f.code} · {f.label}</option>)}
        </select>
      </label>
      <label>
        Referencia / número de operación
        <input value={reference} onChange={(e) => setReference(e.target.value)} maxLength={100} />
      </label>
      <div className="table-wrap">
        <table data-testid="open-invoices">
          <thead><tr><th scope="col">Factura</th><th scope="col">Método</th><th scope="col" className="num">Saldo</th><th scope="col">Aplicar</th></tr></thead>
          <tbody>
            {invoices.map((i) => (
              <tr key={i.id}>
                <td><Link to={`/facturas/${i.id}`}>{folioOf(i)}</Link></td>
                <td>{i.metodo_pago}</td>
                <td className="num"><Money value={i.saldo} /></td>
                <td>
                  <input inputMode="decimal" aria-label={`Aplicar a ${folioOf(i)}`} value={amounts[i.id] ?? ''} placeholder="0.00"
                    onChange={(e) => setAmounts((s) => ({ ...s, [i.id]: e.target.value }))} />
                  <button type="button" className="ghost small" onClick={() => setAmounts((s) => ({ ...s, [i.id]: i.saldo }))}>Saldo</button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="total">Monto del cobro: <strong data-testid="payment-total"><Money value={total} /></strong></p>
      {problems.length > 0 && <ul className="error small">{problems.map((p) => <li key={p}>{p}</li>)}</ul>}
      {error && <p role="alert" className="error">{error}</p>}
      <button type="submit" disabled={create.isPending || problems.length > 0 || rows.length === 0}>Registrar cobro</button>
    </form>
  );
}

function PaymentRow({ p, canWrite, pac }: { p: Payment; canWrite: boolean; pac: string | null }) {
  const { rep, cancel } = usePaymentMutations();
  const [reason, setReason] = useState('');
  const [cancelling, setCancelling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const repCls = p.rep_status === 'vencido' ? 'tag warn' : p.rep_status === 'timbrado' ? 'tag ok' : 'tag';
  return (
    <tr data-testid={`payment-${p.reference ?? p.id}`} className={p.status === 'cancelled' ? 'muted' : undefined}>
      <td>{when(p.paid_at)}</td>
      <td>{p.customer_name}{p.reference && <div className="muted small">{p.reference}</div>}</td>
      <td>{p.allocations.map((a) => <div key={a.invoice_id}><Link to={`/facturas/${a.invoice_id}`}>{folioOf(a)}</Link> · <Money value={a.amount} /> (parc. {a.num_parcialidad})</div>)}</td>
      <td className="num"><Money value={p.amount} /></td>
      <td>
        {p.status === 'cancelled' ? <span className="tag">Cancelado</span> : (
          <span className={repCls} data-testid="rep-status">{REP[p.rep_status]}</span>
        )}
        {p.rep_stamp_mode === 'simulado' && <span className="tag warn">SIMULADO</span>}
        {(p.rep_status === 'pendiente' || p.rep_status === 'vencido') && <div className="muted small">Vence {day(p.rep_due_on)}</div>}
        {error && <div role="alert" className="error small">{error}</div>}
      </td>
      <td>
        {canWrite && p.status === 'active' && (p.rep_status === 'pendiente' || p.rep_status === 'vencido') && (
          <button disabled={rep.isPending || !pac} onClick={() => rep.mutate({ id: p.id, row_version: p.row_version }, { onError: (e) => setError(errorMessage(e)) })}>
            Emitir REP{pac === 'simulado' ? ' (simulado)' : ''}
          </button>
        )}
        {p.rep_uuid && (
          <button className="ghost" onClick={() => download(`/api/v1/payments/${p.id}/rep/xml`).catch((e: unknown) => setError(errorMessage(e)))}>XML</button>
        )}
        {canWrite && p.status === 'active' && !cancelling && <button className="ghost danger" onClick={() => setCancelling(true)}>Cancelar…</button>}
        {cancelling && (
          <form onSubmit={(e) => {
            e.preventDefault();
            cancel.mutate({ id: p.id, row_version: p.row_version, reason }, { onSuccess: () => setCancelling(false), onError: (err) => setError(errorMessage(err)) });
          }}>
            <input aria-label="Motivo de cancelación" value={reason} onChange={(e) => setReason(e.target.value)} placeholder="Motivo" maxLength={500} />
            <button type="submit" className="danger" disabled={!reason.trim() || cancel.isPending}>Confirmar</button>
          </form>
        )}
      </td>
    </tr>
  );
}

export function Collections() {
  const q = usePayments();
  const open = useOpenInvoices();
  const cat = useInvoicingCatalogs();
  const can = useCan();
  const [msg, setMsg] = useState<string | null>(null);
  if (!can.loaded || q.isPending || open.isPending || cat.isPending) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  if (open.isError) return <p role="alert">{errorMessage(open.error)}</p>;
  if (cat.isError) return <p role="alert">{errorMessage(cat.error)}</p>;
  const r = q.data.resumen;
  return (
    <>
      <div className="row-between">
        <h1>Cobranza</h1>
        <Link to="/facturas">← Facturas</Link>
      </div>
      <PacBanner cat={cat.data} />
      <div className="tiles">
        <Tile label="Por cobrar (con IVA)" value={formatAmount(r.por_cobrar)} sub={`facturas abiertas: ${r.facturas_abiertas}`} testId="tile-cxc" />
        <Tile label="REP pendientes" value={String(r.reps_pendientes)} sub="día 5 del mes siguiente al pago" testId="tile-rep" />
        <Tile label="REP vencidos" value={String(r.reps_vencidos)} negative={r.reps_vencidos > 0} />
      </div>
      {msg && <p role="status">{msg}</p>}
      {can.collect && <NewPaymentForm key={open.data.map((i) => i.id + i.saldo).join()} open={open.data} cat={cat.data} onDone={setMsg} />}
      <div className="table-wrap">
        <table data-testid="payments-table">
          <thead>
            <tr>
              <th scope="col">Fecha de pago</th><th scope="col">Cliente</th><th scope="col">Aplicado a</th>
              <th scope="col" className="num">Monto</th><th scope="col">REP</th><th scope="col">Acciones</th>
            </tr>
          </thead>
          <tbody>
            {q.data.payments.length === 0 && <tr><td colSpan={6} className="muted">Sin cobros registrados.</td></tr>}
            {q.data.payments.map((p) => <PaymentRow key={p.id} p={p} canWrite={can.collect} pac={cat.data.pac_mode} />)}
          </tbody>
        </table>
      </div>
    </>
  );
}
