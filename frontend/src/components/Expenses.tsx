import { zodResolver } from '@hookform/resolvers/zod';
import { useState } from 'react';
import { useForm } from 'react-hook-form';
import { z } from 'zod';
import { errorMessage } from '../api/client';
import { useCan, useExpenseMutations, useExpenses } from '../api/hooks';
import { ExpenseCategory } from '../api/schemas';
import { DECIMAL_RE } from '../lib/decimal';
import { Money } from './Money';

export const CATEGORY_LABELS: Record<ExpenseCategory, string> = {
  mano_de_obra: 'Mano de obra',
  subcontrato: 'Subcontrato',
  renta_equipo: 'Renta de equipo',
  fletes: 'Fletes',
  viaticos: 'Viáticos',
  otros: 'Otros',
};

const today = () => {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
};

const Form = z.object({
  category: ExpenseCategory,
  description: z.string().trim().min(1, 'Describe el gasto'),
  reference: z.string().trim().max(100).optional(),
  expense_date: z.string().regex(/^\d{4}-\d{2}-\d{2}$/, 'Fecha inválida'),
  amount: z
    .string()
    .trim()
    .regex(DECIMAL_RE, 'Importe con hasta 6 decimales, sin comas')
    .refine((v) => /[1-9]/.test(v), 'El importe debe ser mayor a cero'),
});
type Form = z.infer<typeof Form>;

/** Gastos de obra capturados en Nexus: lo único, junto con compras y almacén, que cuenta como costo. */
export function Expenses({ projectId }: { projectId: string }) {
  const can = useCan();
  const enabled = can.loaded && (can.writeExpenses || can.seeProfitability);
  const q = useExpenses(projectId, enabled);
  const { create, cancel } = useExpenseMutations(projectId);
  const [error, setError] = useState<string | null>(null);
  const [cancelling, setCancelling] = useState<string | null>(null);
  const [reason, setReason] = useState('');
  const form = useForm<Form>({
    resolver: zodResolver(Form),
    defaultValues: { category: 'mano_de_obra', description: '', reference: '', expense_date: today(), amount: '' },
  });

  if (!enabled) return null;
  const onSubmit = form.handleSubmit((v) => {
    setError(null);
    const { reference, ...rest } = v;
    create.mutate(
      { ...rest, ...(reference ? { reference } : {}) },
      {
        onSuccess: () => form.reset({ ...v, description: '', reference: '', amount: '' }),
        onError: (e) => setError(errorMessage(e)),
      },
    );
  });
  const errs = form.formState.errors;

  return (
    <section className="card" style={{ marginTop: '1rem' }} aria-labelledby="exp-title" data-testid="expenses">
      <h2 id="exp-title">Gastos de obra</h2>
      <p className="muted small">Un gasto no se edita: se cancela con motivo y se captura de nuevo.</p>
      {error && <p role="alert" className="error">{error}</p>}
      {can.writeExpenses && (
        <form className="inline-form" onSubmit={onSubmit} noValidate aria-label="Registrar gasto">
          <label>
            Categoría
            <select {...form.register('category')}>
              {ExpenseCategory.options.map((c) => (
                <option key={c} value={c}>{CATEGORY_LABELS[c]}</option>
              ))}
            </select>
          </label>
          <label>
            Concepto
            <input {...form.register('description')} aria-invalid={!!errs.description} />
          </label>
          <label>
            Referencia
            <input {...form.register('reference')} placeholder="Factura, recibo…" />
          </label>
          <label>
            Fecha
            <input type="date" {...form.register('expense_date')} aria-invalid={!!errs.expense_date} />
          </label>
          <label>
            Importe MXN
            <input {...form.register('amount')} inputMode="decimal" aria-invalid={!!errs.amount} />
          </label>
          <button type="submit" disabled={create.isPending}>Registrar gasto</button>
          {Object.values(errs).map((e) => (
            <span key={e?.message} className="error small">{e?.message}</span>
          ))}
        </form>
      )}
      {q.isPending ? (
        <p>Cargando…</p>
      ) : q.isError ? (
        <p role="alert">{errorMessage(q.error)}</p>
      ) : (
        <div className="table-wrap" style={{ marginTop: '1rem' }}>
          <table data-testid="expenses-table">
            <thead>
              <tr>
                <th scope="col">Fecha</th><th scope="col">Categoría</th><th scope="col">Concepto</th>
                <th scope="col">Referencia</th><th scope="col" className="num">Importe</th>
                <th scope="col"><span className="sr-only">Acciones</span></th>
              </tr>
            </thead>
            <tbody>
              {q.data.length === 0 && <tr><td colSpan={6} className="muted">Sin gastos registrados.</td></tr>}
              {q.data.map((e) => (
                <tr key={e.id} className={e.cancelled_at ? 'cancelled' : undefined}>
                  <td>{e.expense_date}</td>
                  <td>{CATEGORY_LABELS[e.category]}</td>
                  <td>
                    {e.description}
                    {e.cancelled_at && <div className="small muted">Cancelado: {e.cancel_reason}</div>}
                  </td>
                  <td>{e.reference ?? '—'}</td>
                  <td className="num">{e.cancelled_at ? <s><Money value={e.amount} /></s> : <Money value={e.amount} />}</td>
                  <td>
                    {can.writeExpenses && !e.cancelled_at &&
                      (cancelling === e.id ? (
                        <span className="row-inline">
                          <input aria-label="Motivo de cancelación" value={reason} onChange={(ev) => setReason(ev.target.value)} />
                          <button
                            className="danger"
                            disabled={!reason.trim() || cancel.isPending}
                            onClick={() =>
                              cancel.mutate(
                                { id: e.id, row_version: e.row_version, reason },
                                {
                                  onSuccess: () => {
                                    setCancelling(null);
                                    setReason('');
                                  },
                                  onError: (err) => setError(errorMessage(err)),
                                },
                              )
                            }
                          >
                            Confirmar
                          </button>
                        </span>
                      ) : (
                        <button className="ghost" onClick={() => setCancelling(e.id)}>Cancelar</button>
                      ))}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
