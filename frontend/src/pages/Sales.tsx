import { zodResolver } from '@hookform/resolvers/zod';
import { useState } from 'react';
import { useFieldArray, useForm, useWatch } from 'react-hook-form';
import { Link, useNavigate, useParams } from 'react-router';
import { z } from 'zod';
import { errorMessage } from '../api/client';
import { useCan, useCreateProject, useCreateQuotation, useCustomers, useOrder, useOrderAction, useOrders } from '../api/hooks';
import type { OrderStatus } from '../api/schemas';
import { Money } from '../components/Money';
import { DECIMAL_RE, mul, round, sum } from '../lib/decimal';

export const STATUS_LABELS: Record<OrderStatus, string> = {
  quotation: 'Cotización',
  quotation_sent: 'Cotización enviada',
  sale_order: 'Orden de venta',
  cancelled: 'Cancelada',
};

export function SalesList() {
  const orders = useOrders();
  const can = useCan();
  if (orders.isPending) return <p>Cargando…</p>;
  if (orders.isError) return <p role="alert">{errorMessage(orders.error)}</p>;
  return (
    <>
      <div className="row-between">
        <h1>Ventas</h1>
        {can.sell && <Link className="button" to="/ventas/nueva">Nueva cotización</Link>}
      </div>
      <div className="table-wrap">
        <table data-testid="orders-table">
          <thead>
            <tr><th scope="col">Folio</th><th scope="col">Cliente</th><th scope="col">Obra</th><th scope="col">Estado</th><th scope="col" className="num">Total</th></tr>
          </thead>
          <tbody>
            {orders.data.map((o) => (
              <tr key={o.id}>
                <td><Link to={`/ventas/${o.id}`}>{o.folio}</Link></td>
                <td>{o.customer_name}</td>
                <td>{o.nombre_proyecto_obra}</td>
                <td><span className={`status status-${o.status}`}>{STATUS_LABELS[o.status]}</span></td>
                <td className="num"><Money value={o.amount_total} currency={o.currency_id} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

const decimal = z.string().trim().regex(DECIMAL_RE, 'Número con hasta 6 decimales');
const QuotationForm = z.object({
  customer_id: z.string().uuid('Elige un cliente'),
  nombre_proyecto_obra: z.string().trim().min(1, 'Indica la obra'),
  folio_oc_cliente: z.string().trim().optional(),
  lines: z
    .array(z.object({ description: z.string().trim().min(1, 'Descripción requerida'), quantity: decimal, unit_price: decimal }))
    .min(1, 'Agrega al menos una partida'),
});
type QuotationForm = z.infer<typeof QuotationForm>;

export function NewQuotation() {
  const customers = useCustomers();
  const create = useCreateQuotation();
  const navigate = useNavigate();
  const [error, setError] = useState<string | null>(null);
  const form = useForm<QuotationForm>({
    resolver: zodResolver(QuotationForm),
    defaultValues: { customer_id: '', nombre_proyecto_obra: '', folio_oc_cliente: '', lines: [{ description: '', quantity: '1', unit_price: '0' }] },
  });
  const lines = useFieldArray({ control: form.control, name: 'lines' });
  const watched = useWatch({ control: form.control, name: 'lines' });
  const subtotals = (watched ?? []).map((l) =>
    DECIMAL_RE.test(l?.quantity ?? '') && DECIMAL_RE.test(l?.unit_price ?? '') ? mul(l.quantity, l.unit_price) : '0',
  );
  const untaxed = round(sum(subtotals), 2);
  const errors = form.formState.errors;

  const onSubmit = form.handleSubmit((v) => {
    setError(null);
    create.mutate(
      { ...v, folio_oc_cliente: v.folio_oc_cliente || undefined },
      { onSuccess: (o) => navigate(`/ventas/${o.id}`), onError: (e) => setError(errorMessage(e)) },
    );
  });

  return (
    <>
      <p><Link to="/ventas">← Ventas</Link></p>
      <h1>Nueva cotización</h1>
      {error && <p role="alert" className="error">{error}</p>}
      <form className="card form-grid" onSubmit={onSubmit} noValidate>
        <div className="field">
          <label htmlFor="q-customer">Cliente</label>
          <select id="q-customer" {...form.register('customer_id')} aria-invalid={!!errors.customer_id} aria-describedby="err-customer">
            <option value="">Elige…</option>
            {customers.data?.map((c) => <option key={c.id} value={c.id}>{c.legal_name}</option>)}
          </select>
          <span id="err-customer" className="error small">{errors.customer_id?.message}</span>
        </div>
        <div className="field">
          <label htmlFor="q-obra">Nombre del proyecto u obra</label>
          <input id="q-obra" {...form.register('nombre_proyecto_obra')} aria-invalid={!!errors.nombre_proyecto_obra} aria-describedby="err-obra" />
          <span id="err-obra" className="error small">{errors.nombre_proyecto_obra?.message}</span>
        </div>
        <label>
          Folio OC del cliente
          <input {...form.register('folio_oc_cliente')} />
        </label>
        <fieldset>
          <legend>Partidas</legend>
          {lines.fields.map((f, i) => (
            <div key={f.id} className="line-row">
              <label>Descripción<input {...form.register(`lines.${i}.description`)} aria-invalid={!!errors.lines?.[i]?.description} /></label>
              <label>Cantidad<input {...form.register(`lines.${i}.quantity`)} inputMode="decimal" aria-invalid={!!errors.lines?.[i]?.quantity} /></label>
              <label>Precio unitario<input {...form.register(`lines.${i}.unit_price`)} inputMode="decimal" aria-invalid={!!errors.lines?.[i]?.unit_price} /></label>
              <span className="num" aria-label={`Subtotal partida ${i + 1}`}><Money value={round(subtotals[i] ?? '0', 2)} /></span>
              <button type="button" className="ghost" onClick={() => lines.remove(i)} aria-label={`Quitar partida ${i + 1}`}>✕</button>
              {(['description', 'quantity', 'unit_price'] as const).map((k) => {
                const m = errors.lines?.[i]?.[k]?.message;
                return m ? <span key={k} className="error small">{m}</span> : null;
              })}
            </div>
          ))}
          <button type="button" className="ghost" onClick={() => lines.append({ description: '', quantity: '1', unit_price: '0' })}>
            + Partida
          </button>
          {errors.lines?.root && <span className="error small">{errors.lines.root.message}</span>}
        </fieldset>
        <p className="total">Subtotal antes de IVA: <Money value={untaxed} /></p>
        <button type="submit" disabled={create.isPending}>Guardar cotización</button>
      </form>
    </>
  );
}

export function OrderDetail() {
  const { id = '' } = useParams();
  const order = useOrder(id);
  const action = useOrderAction(id);
  const createProject = useCreateProject();
  const can = useCan();
  const navigate = useNavigate();
  const [error, setError] = useState<string | null>(null);
  if (order.isPending) return <p>Cargando…</p>;
  if (order.isError) return <p role="alert">{errorMessage(order.error)}</p>;
  const o = order.data;
  const run = (a: 'send' | 'confirm' | 'cancel' | 'reopen') => {
    setError(null);
    action.mutate({ action: a, row_version: o.row_version }, { onError: (e) => setError(errorMessage(e)) });
  };
  return (
    <>
      <p><Link to="/ventas">← Ventas</Link></p>
      <div className="row-between">
        <h1>{STATUS_LABELS[o.status]} {o.folio}</h1>
        <span className={`status status-${o.status}`} data-testid="order-status">{STATUS_LABELS[o.status]}</span>
      </div>
      <p>{o.customer_name} · {o.nombre_proyecto_obra}{o.folio_oc_cliente ? ` · OC ${o.folio_oc_cliente}` : ''}</p>
      {error && <p role="alert" className="error">{error}</p>}
      <div className="table-wrap">
        <table>
          <thead><tr><th scope="col">Descripción</th><th scope="col" className="num">Cantidad</th><th scope="col" className="num">Precio</th><th scope="col" className="num">Subtotal</th></tr></thead>
          <tbody>
            {o.lines.map((l) => (
              <tr key={l.id}>
                <td>{l.description}</td>
                <td className="num">{l.quantity}</td>
                <td className="num"><Money value={l.unit_price} /></td>
                <td className="num"><Money value={l.subtotal} /></td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr><th colSpan={3} scope="row">Subtotal</th><td className="num"><Money value={o.amount_untaxed} /></td></tr>
            <tr><th colSpan={3} scope="row">IVA</th><td className="num"><Money value={o.amount_tax} /></td></tr>
            <tr><th colSpan={3} scope="row">Total</th><td className="num" data-testid="order-total"><Money value={o.amount_total} currency={o.currency_id} /></td></tr>
          </tfoot>
        </table>
      </div>
      {can.sell && (
        <div className="actions">
          {o.status === 'quotation' && <button onClick={() => run('send')}>Marcar como enviada</button>}
          {(o.status === 'quotation' || o.status === 'quotation_sent') && <button onClick={() => run('confirm')}>Confirmar orden de venta</button>}
          {o.status !== 'cancelled' && <button className="danger" onClick={() => run('cancel')}>Cancelar</button>}
          {o.status === 'cancelled' && <button onClick={() => run('reopen')}>Volver a cotización</button>}
        </div>
      )}
      {o.status === 'sale_order' && can.readInvoices && (
        <p><Link className="button" to={`/ventas/${o.id}/facturar`} data-testid="invoice-order">{can.bill ? 'Facturar' : 'Ver facturación'}</Link></p>
      )}
      {o.status !== 'cancelled' && (can.moveKanban || can.sell) && (
        <button
          className="ghost"
          onClick={() =>
            createProject.mutate(
              { name: o.nombre_proyecto_obra, sales_order_id: o.id, stage: 'mh' },
              { onSuccess: (p) => navigate(`/obras/${p.id}`), onError: (e) => setError(errorMessage(e)) },
            )
          }
        >
          Crear obra ligada a {o.folio}
        </button>
      )}
    </>
  );
}
