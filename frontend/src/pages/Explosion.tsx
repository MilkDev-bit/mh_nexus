import { zodResolver } from '@hookform/resolvers/zod';
import { createColumnHelper, flexRender, getCoreRowModel, useReactTable } from '@tanstack/react-table';
import { useVirtualizer } from '@tanstack/react-virtual';
import { useMemo, useRef, useState } from 'react';
import { useForm } from 'react-hook-form';
import { Link, useParams } from 'react-router';
import { z } from 'zod';
import { errorMessage } from '../api/client';
import { useBudgetMutations, useCan, useExplosion, useProjects } from '../api/hooks';
import type { BudgetLine } from '../api/schemas';
import { ExecutionPanel } from '../components/ExecutionPanel';
import { Money } from '../components/Money';
import { DECIMAL_RE, formatQty } from '../lib/decimal';

const decimal = z.string().trim().regex(DECIMAL_RE, 'Usa un número con hasta 6 decimales');

const NewLine = z.object({
  description: z.string().trim().min(1, 'Requerido'),
  unit: z.string().trim().min(1, 'Requerido'),
  quantity: decimal,
  unit_cost: z.union([decimal, z.literal('')]).optional(),
});
type NewLine = z.infer<typeof NewLine>;

function EditableDecimal(props: { value: string; label: string; onCommit: (v: string) => void; disabled: boolean }) {
  const [v, setV] = useState(formatQty(props.value));
  const [bad, setBad] = useState(false);
  if (props.disabled) return <span className="num">{formatQty(props.value)}</span>;
  return (
    <input
      className={`num cell-input${bad ? ' invalid' : ''}`}
      aria-label={props.label}
      aria-invalid={bad}
      value={v}
      inputMode="decimal"
      onChange={(e) => setV(e.target.value)}
      onBlur={() => {
        const ok = DECIMAL_RE.test(v.trim());
        setBad(!ok);
        if (ok && v.trim() !== formatQty(props.value)) props.onCommit(v.trim());
      }}
      onKeyDown={(e) => e.key === 'Enter' && (e.target as HTMLInputElement).blur()}
    />
  );
}

const col = createColumnHelper<BudgetLine>();

export function Explosion() {
  const { id = '' } = useParams();
  const project = useProjects().data?.find((p) => p.id === id);
  const q = useExplosion(id);
  const can = useCan();
  const { add, patch } = useBudgetMutations(id);
  const [error, setError] = useState<string | null>(null);
  const form = useForm<NewLine>({ resolver: zodResolver(NewLine), defaultValues: { description: '', unit: '', quantity: '', unit_cost: '' } });

  const costs = q.data?.costs_visible ?? false;
  const columns = useMemo(() => {
    const onErr = (e: unknown) => setError(errorMessage(e));
    const base = [
      col.accessor('sequence', { header: '#', cell: (c) => <span className="num">{c.getValue()}</span> }),
      col.accessor('description', { header: 'Descripción' }),
      col.accessor('unit', { header: 'Unidad' }),
      col.accessor('quantity', {
        header: 'Cantidad',
        cell: (c) => (
          <EditableDecimal
            key={`${c.row.original.id}:${c.row.original.row_version}`}
            label={`Cantidad de ${c.row.original.description}`}
            value={c.getValue()}
            disabled={!can.editQuantities}
            onCommit={(quantity) =>
              patch.mutate({ line: c.row.original.id, row_version: c.row.original.row_version, quantity }, { onError: onErr })
            }
          />
        ),
      }),
    ];
    if (!costs) return base;
    return [
      ...base,
      col.accessor('unit_cost', {
        header: 'Costo unitario',
        cell: (c) =>
          can.editCosts ? (
            <EditableDecimal
              key={`${c.row.original.id}:${c.row.original.row_version}`}
              label={`Costo de ${c.row.original.description}`}
              value={c.getValue() ?? '0'}
              disabled={false}
              onCommit={(unit_cost) =>
                patch.mutate({ line: c.row.original.id, row_version: c.row.original.row_version, unit_cost }, { onError: onErr })
              }
            />
          ) : (
            <Money value={c.getValue()} />
          ),
      }),
      col.accessor('subtotal', { header: 'Subtotal', cell: (c) => <Money value={c.getValue()} /> }),
    ];
  }, [costs, can.editCosts, can.editQuantities, patch]);

  const table = useReactTable({ data: q.data?.lines ?? [], columns, getCoreRowModel: getCoreRowModel() });
  const rows = table.getRowModel().rows;
  const scrollRef = useRef<HTMLDivElement>(null);
  // Virtualización: miles de partidas sin perder fluidez.
  const virtual = useVirtualizer({ count: rows.length, getScrollElement: () => scrollRef.current, estimateSize: () => 44, overscan: 12 });
  const items = virtual.getVirtualItems();
  const padTop = items[0]?.start ?? 0;
  const padBottom = items.length ? virtual.getTotalSize() - (items[items.length - 1]?.end ?? 0) : 0;

  const onAdd = form.handleSubmit((v) => {
    setError(null);
    const body = { description: v.description, unit: v.unit, quantity: v.quantity, ...(v.unit_cost ? { unit_cost: v.unit_cost } : {}) };
    add.mutate(body, { onSuccess: () => form.reset(), onError: (e) => setError(errorMessage(e)) });
  });

  if (q.isPending) return <p>Cargando explosión…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const colCount = table.getVisibleLeafColumns().length;
  return (
    <>
      <p><Link to="/obras">← Obras</Link></p>
      <h1>{project?.name ?? 'Obra'} · Explosión de Insumos</h1>
      <p className="actions" style={{ margin: '0 0 0.75rem' }}>
        {can.seeProfitability && <Link to={`/rentabilidad/${id}`}>Rentabilidad</Link>}
        {can.writeExpenses && <Link to={`/obras/${id}/gastos`}>Gastos de obra</Link>}
      </p>
      {!costs && <p className="muted" data-testid="costs-hidden">Los costos están ocultos para tu rol.</p>}
      {error && <p role="alert" className="error">{error}</p>}
      <div className="table-wrap" ref={scrollRef} data-testid="explosion-table">
        <table>
          <thead>
            {table.getHeaderGroups().map((hg) => (
              <tr key={hg.id}>
                {hg.headers.map((h) => (
                  <th key={h.id} scope="col">{flexRender(h.column.columnDef.header, h.getContext())}</th>
                ))}
              </tr>
            ))}
          </thead>
          <tbody>
            {padTop > 0 && <tr style={{ height: padTop }}><td colSpan={colCount} /></tr>}
            {items.map((vi) => {
              const r = rows[vi.index];
              if (!r) return null;
              return (
                <tr key={r.id} data-index={vi.index} ref={virtual.measureElement}>
                  {r.getVisibleCells().map((c) => (
                    <td key={c.id}>{flexRender(c.column.columnDef.cell, c.getContext())}</td>
                  ))}
                </tr>
              );
            })}
            {padBottom > 0 && <tr style={{ height: padBottom }}><td colSpan={colCount} /></tr>}
          </tbody>
          {costs && (
            <tfoot>
              <tr>
                <th colSpan={colCount - 1} scope="row">Presupuestado</th>
                <td data-testid="presupuestado"><Money value={q.data.presupuestado} /></td>
              </tr>
            </tfoot>
          )}
        </table>
      </div>
      {can.editQuantities && (
        <form className="card inline-form" onSubmit={onAdd} noValidate aria-label="Agregar partida">
          <label>Descripción<input {...form.register('description')} aria-invalid={!!form.formState.errors.description} /></label>
          <label>Unidad<input {...form.register('unit')} /></label>
          <label>Cantidad<input {...form.register('quantity')} inputMode="decimal" aria-invalid={!!form.formState.errors.quantity} /></label>
          {can.editCosts && <label>Costo unitario<input {...form.register('unit_cost')} inputMode="decimal" /></label>}
          <button type="submit" disabled={add.isPending}>Agregar partida</button>
          {Object.values(form.formState.errors).map((e) => (
            <span key={e?.message} className="error small">{e?.message}</span>
          ))}
        </form>
      )}
      <ExecutionPanel projectId={id} />
    </>
  );
}
