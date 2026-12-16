import { useState } from 'react';
import { Link, useParams } from 'react-router';
import { errorMessage } from '../api/client';
import { useCan, usePurchaseMutations, usePurchaseOrder, usePurchaseOrders } from '../api/hooks';
import type { PoLine, PoStatus, PurchaseOrder } from '../api/schemas';
import { Money } from '../components/Money';
import { DECIMAL_RE, formatQty, isPositive, sub } from '../lib/decimal';

export const PO_STATUS: Record<PoStatus, string> = {
  draft: 'Borrador',
  approved: 'Aprobada',
  partially_received: 'Recibida parcial',
  received: 'Recibida',
  cancelled: 'Cancelada',
};

const PROBLEM_LABELS: Record<string, string> = {
  emisor_distinto_al_proveedor: 'El emisor del XML no es el proveedor de la OC',
  moneda_distinta: 'La moneda no coincide',
  importe_distinto_a_lo_recibido: 'El importe no coincide con lo recibido',
};

export function PurchasesList() {
  const q = usePurchaseOrders();
  if (q.isPending) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  return (
    <>
      <h1>Compras</h1>
      <p className="muted small">Las requisiciones se generan desde la Explosión de Insumos de cada obra.</p>
      <div className="table-wrap">
        <table data-testid="purchases-table">
          <thead>
            <tr>
              <th scope="col">Folio</th><th scope="col">Proveedor</th><th scope="col">Obra</th>
              <th scope="col">Estado</th><th scope="col" className="num">Subtotal</th>
            </tr>
          </thead>
          <tbody>
            {q.data.length === 0 && <tr><td colSpan={5} className="muted">Sin órdenes de compra.</td></tr>}
            {q.data.map((o) => (
              <tr key={o.id}>
                <td><Link to={`/compras/${o.id}`}>{o.folio}</Link></td>
                <td>{o.supplier_name}</td>
                <td>{o.project_name ?? <span className="muted">Almacén general</span>}</td>
                <td><span className={`status po-${o.status}`}>{PO_STATUS[o.status]}</span></td>
                <td className="num"><Money value={o.amount_untaxed} currency={o.currency_id} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

const remaining = (l: PoLine) => sub(l.quantity, l.quantity_received);

function ReceiveForm({ po, onDone }: { po: PurchaseOrder; onDone: (msg: string | null, err: string | null) => void }) {
  const { receive } = usePurchaseMutations(po.id, po.project_id);
  const open = po.lines.filter((l) => isPositive(remaining(l)));
  const [qty, setQty] = useState<Record<string, string>>(() =>
    Object.fromEntries(open.map((l) => [l.id, formatQty(remaining(l))])),
  );
  const invalid = open.filter((l) => {
    const v = (qty[l.id] ?? '').trim();
    return v !== '' && !DECIMAL_RE.test(v);
  });
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const lines = open
      .map((l) => ({ line_id: l.id, quantity: (qty[l.id] ?? '').trim() }))
      .filter((l) => l.quantity !== '' && DECIMAL_RE.test(l.quantity) && isPositive(l.quantity));
    if (lines.length === 0 || invalid.length) return;
    receive.mutate(lines, {
      onSuccess: (p) => onDone(`Recepción registrada. Estado: ${PO_STATUS[p.status]}.`, null),
      onError: (err) => onDone(null, errorMessage(err)),
    });
  };
  if (open.length === 0) return null;
  return (
    <form className="card form-grid" onSubmit={submit} aria-label="Registrar recepción" noValidate>
      <h2>Registrar recepción</h2>
      {open.map((l) => (
        <label key={l.id}>
          {l.description} (pendiente {formatQty(remaining(l))} {l.unit})
          <input
            inputMode="decimal"
            value={qty[l.id] ?? ''}
            aria-invalid={invalid.includes(l)}
            onChange={(e) => setQty((s) => ({ ...s, [l.id]: e.target.value }))}
          />
        </label>
      ))}
      <button type="submit" disabled={receive.isPending || invalid.length > 0}>Recibir</button>
    </form>
  );
}

function InvoiceUpload({ po, onDone }: { po: PurchaseOrder; onDone: (msg: string | null, err: string | null) => void }) {
  const { invoice } = usePurchaseMutations(po.id, po.project_id);
  return (
    <div className="card form-grid">
      <h2>XML del proveedor (CFDI 4.0)</h2>
      <label>
        Archivo XML
        <input
          type="file"
          accept=".xml,application/xml,text/xml"
          disabled={invoice.isPending}
          onChange={async (e) => {
            const file = e.target.files?.[0];
            e.target.value = '';
            if (!file) return;
            if (file.size > 2 * 1024 * 1024) return onDone(null, 'El archivo es demasiado grande (máximo 2 MiB).');
            invoice.mutate(await file.text(), {
              onSuccess: (inv) =>
                onDone(inv.match_status === 'matched' ? 'XML conciliado contra lo recibido.' : 'XML guardado con diferencias.', null),
              onError: (err) => onDone(null, errorMessage(err)),
            });
          }}
        />
      </label>
      <p className="muted small">Solo se lee el XML; el estatus ante el SAT queda pendiente de verificación.</p>
    </div>
  );
}

export function PurchaseDetail() {
  const { id = '' } = useParams();
  const q = usePurchaseOrder(id);
  const can = useCan();
  const { action } = usePurchaseMutations(id, q.data?.project_id ?? null);
  const [msg, setMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const done = (m: string | null, e: string | null) => {
    setMsg(m);
    setError(e);
  };

  if (q.isPending) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const po = q.data;
  const mine = po.created_by !== null && po.created_by === can.userId;
  const run = (a: 'approve' | 'cancel') =>
    action.mutate(
      { action: a, row_version: po.row_version },
      { onSuccess: () => done(a === 'approve' ? 'OC aprobada.' : 'OC cancelada.', null), onError: (e) => done(null, errorMessage(e)) },
    );

  return (
    <>
      <p><Link to="/compras">← Compras</Link></p>
      <div className="row-between">
        <h1>
          {po.folio} · {po.supplier_name}{' '}
          <span className={`status po-${po.status}`} data-testid="po-status">{PO_STATUS[po.status]}</span>
        </h1>
      </div>
      <p className="muted">
        {po.project_id ? <>Obra: <Link to={`/obras/${po.project_id}`}>{po.project_name}</Link></> : 'Almacén general'}
      </p>
      {msg && <p role="status">{msg}</p>}
      {error && <p role="alert" className="error">{error}</p>}
      {can.buy && (
        <div className="actions">
          {po.status === 'draft' && (
            <button
              onClick={() => run('approve')}
              disabled={action.isPending || mine}
              title={mine ? 'La aprueba otra persona de Compras' : undefined}
            >
              Aprobar
            </button>
          )}
          {(po.status === 'draft' || po.status === 'approved') && (
            <button className="danger" onClick={() => run('cancel')} disabled={action.isPending}>Cancelar OC</button>
          )}
        </div>
      )}
      {can.buy && po.status === 'draft' && mine && (
        <p className="muted small" data-testid="maker-checker">Creaste esta OC: debe aprobarla otra persona de Compras.</p>
      )}
      <div className="table-wrap">
        <table data-testid="po-lines">
          <thead>
            <tr>
              <th scope="col">#</th><th scope="col">Descripción</th><th scope="col">Unidad</th>
              <th scope="col" className="num">Cantidad</th><th scope="col" className="num">Recibido</th>
              <th scope="col" className="num">Costo unitario</th><th scope="col" className="num">Subtotal</th>
            </tr>
          </thead>
          <tbody>
            {po.lines.map((l) => (
              <tr key={l.id}>
                <td className="num">{l.sequence}</td>
                <td>{l.description}{!l.budget_line_id && <span className="tag warn"> fuera de presupuesto</span>}</td>
                <td>{l.unit}</td>
                <td className="num">{formatQty(l.quantity)}</td>
                <td className="num">{formatQty(l.quantity_received)}</td>
                <td className="num"><Money value={l.unit_cost} /></td>
                <td className="num"><Money value={l.subtotal} /></td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr>
              <th colSpan={6} scope="row">Subtotal</th>
              <td className="num"><Money value={po.amount_untaxed} currency={po.currency_id} /></td>
            </tr>
          </tfoot>
        </table>
      </div>
      <div className="two-col">
        {can.buy && (po.status === 'approved' || po.status === 'partially_received') && (
          <ReceiveForm key={po.row_version} po={po} onDone={done} />
        )}
        {can.buy && po.status !== 'draft' && po.status !== 'cancelled' && <InvoiceUpload po={po} onDone={done} />}
      </div>
      {po.invoices.length > 0 && (
        <section className="card" data-testid="invoices">
          <h2>Facturas del proveedor</h2>
          <ul className="plain">
            {po.invoices.map((i) => (
              <li key={i.id}>
                <code>{i.sat_uuid}</code> · RFC {i.issuer_rfc} · <Money value={i.total} />{' '}
                <span className={`tag ${i.match_status === 'matched' ? 'ok' : 'warn'}`}>
                  {i.match_status === 'matched' ? 'Conciliada' : 'Con diferencias'}
                </span>{' '}
                <span className="tag">SAT: {i.sat_status === 'pending' ? 'sin verificar' : i.sat_status}</span>
                {(i.match_detail.problemas ?? []).map((p) => (
                  <div key={p} className="error small">{PROBLEM_LABELS[p] ?? p}</div>
                ))}
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}
