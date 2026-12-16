import { useState } from 'react';
import { useNavigate } from 'react-router';
import { errorMessage } from '../api/client';
import { useCan, useExecution, useRequisition, useSuppliers } from '../api/hooks';
import type { ExecutionLine } from '../api/schemas';
import { formatQty, isNegative, isPositive } from '../lib/decimal';
import { Money } from './Money';

function Qty({ v }: { v: string }) {
  return <span className={`num${isNegative(v) ? ' negative' : ''}`}>{formatQty(v)}</span>;
}

function Alerts({ l }: { l: ExecutionLine }) {
  return (
    <>
      {l.over_quantity && <span className="tag warn">excede cantidad</span>}{' '}
      {l.over_cost && <span className="tag warn">costo arriba de presupuesto</span>}
    </>
  );
}

/** Ejecución real de la Explosión: lo comprometido en OC, recibido, salidas y devoluciones. */
export function ExecutionPanel({ projectId }: { projectId: string }) {
  const can = useCan();
  const q = useExecution(projectId, can.loaded && can.seeExecution);
  const suppliers = useSuppliers();
  const requisition = useRequisition(projectId);
  const navigate = useNavigate();
  const [supplier, setSupplier] = useState('');
  const [error, setError] = useState<string | null>(null);

  if (!can.loaded || !can.seeExecution) return null;
  if (q.isPending) return <p>Cargando ejecución…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const ex = q.data;
  const costs = ex.costs_visible;
  const shortages = ex.lines.some((l) => isPositive(l.pending_qty));

  return (
    <section className="card" style={{ marginTop: '1rem' }} aria-labelledby="exec-title" data-testid="execution">
      <h2 id="exec-title">Ejecución contra presupuesto</h2>
      {error && <p role="alert" className="error">{error}</p>}
      {can.buy && (
        <div className="exec-toolbar">
          <label>
            Proveedor
            <select value={supplier} onChange={(e) => setSupplier(e.target.value)}>
              <option value="">Elige proveedor…</option>
              {suppliers.data?.map((s) => (
                <option key={s.id} value={s.id}>{s.legal_name}{s.rfc ? ` · ${s.rfc}` : ''}</option>
              ))}
            </select>
          </label>
          <button
            disabled={!supplier || !shortages || requisition.isPending}
            onClick={() =>
              requisition.mutate(
                { supplier_id: supplier },
                { onSuccess: (po) => navigate(`/compras/${po.id}`), onError: (e) => setError(errorMessage(e)) },
              )
            }
          >
            Generar requisición desde faltantes
          </button>
          {!shortages && <span className="muted small">Sin faltantes por comprar.</span>}
        </div>
      )}
      <div className="table-wrap">
        <table data-testid="execution-table">
          <thead>
            <tr>
              <th scope="col">#</th>
              <th scope="col">Descripción</th>
              <th scope="col" className="num">Presupuesto</th>
              <th scope="col" className="num">Comprometido</th>
              <th scope="col" className="num">Recibido</th>
              <th scope="col" className="num">Salidas</th>
              <th scope="col" className="num">Devoluciones</th>
              <th scope="col" className="num">Pendiente</th>
              {costs && <th scope="col" className="num">Pendiente $</th>}
              <th scope="col">Alertas</th>
            </tr>
          </thead>
          <tbody>
            {ex.lines.map((l) => (
              <tr key={l.budget_line_id} data-testid={`exec-${l.sequence}`}>
                <td className="num">{l.sequence}</td>
                <td>{l.description} <span className="muted small">({l.unit})</span></td>
                <td className="num"><Qty v={l.budget_qty} /></td>
                <td className="num"><Qty v={l.committed_qty} /></td>
                <td className="num"><Qty v={l.received_qty} /></td>
                <td className="num"><Qty v={l.issued_qty} /></td>
                <td className="num"><Qty v={l.returned_qty} /></td>
                <td className="num" data-testid="pending"><Qty v={l.pending_qty} /></td>
                {costs && <td className="num"><Money value={l.pending_amt} /></td>}
                <td><Alerts l={l} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {ex.unbudgeted.length > 0 && (
        <>
          <h2 style={{ marginTop: '1rem' }}>Fuera de presupuesto</h2>
          <ul className="plain" data-testid="unbudgeted">
            {ex.unbudgeted.map((u, i) => (
              <li key={`${u.ref_folio ?? ''}-${i}`}>
                <span className="tag warn">{u.source === 'purchase' ? 'Compra' : u.source === 'return' ? 'Devolución' : 'Salida'}</span>{' '}
                {u.ref_folio && <code>{u.ref_folio}</code>} {u.description}: {formatQty(u.quantity)} {u.unit}
                {costs && <> · <Money value={u.amount} /></>}
              </li>
            ))}
          </ul>
        </>
      )}
      {costs && ex.totals && (
        <dl className="totals" data-testid="exec-totals">
          <div><dt>Presupuestado</dt><dd><Money value={ex.totals.presupuestado} /></dd></div>
          <div><dt>Comprometido</dt><dd><Money value={ex.totals.comprometido} /></dd></div>
          <div><dt>Recibido</dt><dd><Money value={ex.totals.recibido} /></dd></div>
          <div><dt>Salidas netas</dt><dd><Money value={ex.totals.salidas} /></dd></div>
          <div><dt>Fuera de presupuesto</dt><dd><Money value={ex.totals.fuera_de_presupuesto} /></dd></div>
          <div><dt>Pendiente</dt><dd><Money value={ex.totals.pendiente} /></dd></div>
        </dl>
      )}
      {!costs && <p className="muted small">Ves cantidades; los importes están ocultos para tu rol.</p>}
    </section>
  );
}
