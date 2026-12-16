import { useMemo, useState } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router';
import { download, errorMessage } from '../api/client';
import {
  useCan,
  useInvoice,
  useInvoiceable,
  useInvoiceMutations,
  useInvoices,
  useInvoicingCatalogs,
  type NewInvoiceBody,
} from '../api/hooks';
import type { InvoiceDetail as Detail, InvoiceStatus, Invoiceable, InvoicingCatalogs } from '../api/schemas';
import { Money } from '../components/Money';
import { DECIMAL_RE, cmp, formatAmount, formatQty, isPositive, mul, round, sum } from '../lib/decimal';

export const INVOICE_STATUS: Record<InvoiceStatus, string> = {
  draft: 'Borrador',
  stamped: 'Timbrada',
  cancel_pending: 'Cancelación en proceso',
  cancelled: 'Cancelada',
  discarded: 'Descartada',
};

export const folioOf = (i: { serie: string; folio: number | null }) => (i.folio === null ? `${i.serie} (borrador)` : `${i.serie}${i.folio}`);

/** Fecha y hora en la Ciudad de México, sin importar la zona del navegador. */
export const when = (iso: string | null) =>
  iso ? new Date(iso).toLocaleString('es-MX', { dateStyle: 'medium', timeStyle: 'short', timeZone: 'America/Mexico_City' }) : '—';

/** Aviso permanente del modo de timbrado: nadie debe confundir un CFDI simulado con uno real. */
export function PacBanner({ cat }: { cat: InvoicingCatalogs | undefined }) {
  if (!cat) return null;
  if (cat.pac_mode === 'simulado') {
    return (
      <p className="banner warn" role="note" data-testid="pac-banner">
        <strong>Timbrado SIMULADO.</strong> Los CFDI de este ambiente no tienen sello ni timbre del SAT y no tienen validez fiscal.
        Para timbrar de verdad falta contratar un PAC y cargar el CSD de cada razón social en su bóveda.
      </p>
    );
  }
  if (cat.pac_mode === null) {
    return <p className="banner warn" role="note" data-testid="pac-banner">El timbrado no está configurado en el servidor: se pueden capturar borradores, no timbrar.</p>;
  }
  return null;
}

function StampTag({ mode }: { mode: string | null }) {
  return mode === 'simulado' ? <span className="tag warn" title="Sin validez fiscal">SIMULADO</span> : null;
}

export function InvoicesList() {
  const q = useInvoices();
  const cat = useInvoicingCatalogs();
  const can = useCan();
  const [status, setStatus] = useState<'all' | InvoiceStatus>('all');
  if (!can.loaded || q.isPending) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const rows = q.data.filter((i) => status === 'all' || i.status === status);
  return (
    <>
      <div className="row-between">
        <h1>Facturas</h1>
        {can.collect && <Link to="/cobranza">Cobranza →</Link>}
      </div>
      <PacBanner cat={cat.data} />
      <p className="muted small">Las facturas se crean desde una orden de venta confirmada (Ventas → OV → Facturar).</p>
      <label className="inline">
        Estado{' '}
        <select value={status} onChange={(e) => setStatus(e.target.value as typeof status)}>
          <option value="all">Todas</option>
          {Object.entries(INVOICE_STATUS).map(([k, v]) => <option key={k} value={k}>{v}</option>)}
        </select>
      </label>
      <div className="table-wrap">
        <table data-testid="invoices-table">
          <thead>
            <tr>
              <th scope="col">Folio</th><th scope="col">Cliente</th><th scope="col">OV</th><th scope="col">Obra</th>
              <th scope="col">Método</th><th scope="col">Estado</th>
              <th scope="col" className="num">Total</th><th scope="col" className="num">Saldo</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <tr><td colSpan={8} className="muted">Sin facturas.</td></tr>}
            {rows.map((i) => (
              <tr key={i.id}>
                <td><Link to={`/facturas/${i.id}`}>{folioOf(i)}</Link></td>
                <td>{i.receptor_nombre}<div className="muted small">{i.receptor_rfc}</div></td>
                <td>{i.sales_order_folio}</td>
                <td>{i.project_name ?? '—'}</td>
                <td>{i.metodo_pago}</td>
                <td><span className={`status inv-${i.status}`}>{INVOICE_STATUS[i.status]}</span> <StampTag mode={i.stamp_mode} /></td>
                <td className="num"><Money value={i.total} currency={i.currency_id} /></td>
                <td className="num"><Money value={i.saldo} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

// ---------------------------------------------------------------------
// Nueva factura desde la OV
// ---------------------------------------------------------------------
interface LineDraft {
  include: boolean;
  quantity: string;
  clave_prod_serv: string;
  clave_unidad: string;
  retention: string;
}

const lineAmounts = (qty: string, price: string, rate: string, ret: string) => {
  const importe = round(mul(qty, price), 2);
  const iva = round(mul(importe, rate), 2);
  const retenido = round(mul(importe, ret), 2);
  return { importe, iva, retenido };
};

function NewInvoiceForm({ inv, cat }: { inv: Invoiceable; cat: InvoicingCatalogs }) {
  const [params] = useSearchParams();
  const replaces = params.get('sustituye') ?? undefined;
  const { create } = useInvoiceMutations();
  const navigate = useNavigate();
  const regimen = inv.customer.tax_regime ?? '';
  const usos = cat.usos.filter((u) => u.regimenes.includes(regimen) && u.code !== 'CP01');
  const [uso, setUso] = useState(usos.find((u) => u.code === 'G03')?.code ?? usos[0]?.code ?? '');
  const [metodo, setMetodo] = useState<'PUE' | 'PPD'>('PPD');
  const [forma, setForma] = useState('03');
  const [condiciones, setCondiciones] = useState('');
  const [nombre, setNombre] = useState(inv.customer.legal_name.toUpperCase());
  const [error, setError] = useState<string | null>(null);
  const [lines, setLines] = useState<Record<string, LineDraft>>(() =>
    Object.fromEntries(
      inv.lines.map((l) => [
        l.id,
        {
          include: isPositive(l.disponible),
          quantity: formatQty(l.disponible),
          clave_prod_serv: l.clave_prod_serv ?? '',
          clave_unidad: l.unit === 'servicio' ? 'E48' : '',
          retention: '0',
        },
      ]),
    ),
  );
  const set = (id: string, patch: Partial<LineDraft>) => setLines((s) => ({ ...s, [id]: { ...s[id]!, ...patch } }));

  const chosen = inv.lines.filter((l) => lines[l.id]?.include);
  const problems: string[] = [];
  for (const l of chosen) {
    const d = lines[l.id]!;
    if (!DECIMAL_RE.test(d.quantity.trim()) || !isPositive(d.quantity.trim())) problems.push(`Partida ${l.sequence}: cantidad inválida`);
    else if (cmp(d.quantity.trim(), l.disponible) > 0) problems.push(`Partida ${l.sequence}: excede lo disponible (${formatQty(l.disponible)})`);
    if (!/^\d{8}$/.test(d.clave_prod_serv.trim())) problems.push(`Partida ${l.sequence}: ClaveProdServ de 8 dígitos`);
    if (!/^[A-Z0-9]{2,3}$/.test(d.clave_unidad.trim().toUpperCase())) problems.push(`Partida ${l.sequence}: ClaveUnidad (p. ej. E48, H87)`);
  }
  if (chosen.length === 0) problems.push('Elige al menos una partida');
  if (!uso) problems.push('El régimen del cliente no admite ningún UsoCFDI de ingreso');

  const totals = useMemo(() => {
    const rows = chosen
      .filter((l) => DECIMAL_RE.test(lines[l.id]!.quantity.trim()))
      .map((l) => lineAmounts(lines[l.id]!.quantity.trim(), l.unit_price, l.tax_rate, lines[l.id]!.retention));
    const subtotal = sum(rows.map((r) => r.importe));
    const iva = sum(rows.map((r) => r.iva));
    const ret = sum(rows.map((r) => r.retenido));
    return { subtotal, iva, ret, total: round(sum([subtotal, iva, `-${ret}`]), 2) };
  }, [chosen, lines]);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (problems.length) return;
    setError(null);
    const body: NewInvoiceBody = {
      uso_cfdi: uso,
      metodo_pago: metodo,
      forma_pago: metodo === 'PPD' ? '99' : forma,
      condiciones_pago: condiciones.trim() || undefined,
      receptor_nombre: nombre.trim(),
      replaces_invoice_id: replaces,
      lines: chosen.map((l) => {
        const d = lines[l.id]!;
        return {
          sales_order_line_id: l.id,
          quantity: d.quantity.trim(),
          clave_prod_serv: d.clave_prod_serv.trim(),
          clave_unidad: d.clave_unidad.trim().toUpperCase(),
          iva_retention_rate: d.retention === '0' ? undefined : d.retention,
        };
      }),
    };
    create.mutate(
      { order: inv.sales_order_id, body },
      { onSuccess: (d) => navigate(`/facturas/${d.id}`), onError: (err) => setError(errorMessage(err)) },
    );
  };

  return (
    <form className="card form-grid" onSubmit={submit} aria-label="Nueva factura" noValidate>
      {replaces && <p className="tag warn">Esta factura sustituye a otra (CFDI relacionado tipo 04). Después cancela la original con motivo 01.</p>}
      <fieldset>
        <legend>Receptor</legend>
        <p className="small">
          RFC <strong>{inv.customer.rfc}</strong> · Régimen {regimen} · CP {inv.customer.postal_code}
        </p>
        <label>
          Nombre (como en la Constancia de Situación Fiscal, sin “S.A. de C.V.”)
          <input value={nombre} onChange={(e) => setNombre(e.target.value)} maxLength={254} />
        </label>
        <label>
          Uso del CFDI
          <select value={uso} onChange={(e) => setUso(e.target.value)} data-testid="uso-cfdi">
            {usos.map((u) => <option key={u.code} value={u.code}>{u.code} · {u.label}</option>)}
          </select>
        </label>
      </fieldset>
      <fieldset>
        <legend>Pago</legend>
        <label>
          Método de pago
          <select value={metodo} onChange={(e) => setMetodo(e.target.value as 'PUE' | 'PPD')} data-testid="metodo-pago">
            {cat.metodos_pago.map((m) => <option key={m.code} value={m.code}>{m.code} · {m.label}</option>)}
          </select>
        </label>
        <label>
          Forma de pago
          <select value={metodo === 'PPD' ? '99' : forma} disabled={metodo === 'PPD'} onChange={(e) => setForma(e.target.value)}>
            {cat.formas_pago
              .filter((f) => (metodo === 'PPD' ? f.code === '99' : f.code !== '99'))
              .map((f) => <option key={f.code} value={f.code}>{f.code} · {f.label}</option>)}
          </select>
        </label>
        <p className="muted small">
          {metodo === 'PPD'
            ? 'PPD: la forma de pago va como 99 y cada cobro requiere su Recibo Electrónico de Pago a más tardar el día 5 del mes siguiente.'
            : 'PUE: úsalo solo si el cliente paga a más tardar el último día del mes de emisión.'}
        </p>
        <label>
          Condiciones de pago
          <input value={condiciones} onChange={(e) => setCondiciones(e.target.value)} maxLength={1000} placeholder="Estimación 1, 30 días…" />
        </label>
      </fieldset>
      <fieldset>
        <legend>Partidas de {inv.folio}</legend>
        <div className="table-wrap">
          <table className="compact" data-testid="invoice-lines-form">
            <thead>
              <tr>
                <th scope="col">Incluir</th><th scope="col">Descripción</th><th scope="col" className="num">Disponible</th>
                <th scope="col">Cantidad</th><th scope="col">ClaveProdServ</th><th scope="col">ClaveUnidad</th>
                <th scope="col">Retención IVA</th><th scope="col" className="num">Importe</th>
              </tr>
            </thead>
            <tbody>
              {inv.lines.map((l) => {
                const d = lines[l.id]!;
                const ok = DECIMAL_RE.test(d.quantity.trim());
                return (
                  <tr key={l.id} data-testid={`inv-line-${l.sequence}`}>
                    <td>
                      <input type="checkbox" checked={d.include} disabled={!isPositive(l.disponible)} aria-label={`Incluir partida ${l.sequence}`}
                        onChange={(e) => set(l.id, { include: e.target.checked })} />
                    </td>
                    <td>{l.description}<div className="muted small"><Money value={l.unit_price} /> + IVA {round(mul(l.tax_rate, '100'), 0)} %</div></td>
                    <td className="num">{formatQty(l.disponible)} {l.unit}</td>
                    <td><input inputMode="decimal" value={d.quantity} aria-label={`Cantidad partida ${l.sequence}`} onChange={(e) => set(l.id, { quantity: e.target.value })} /></td>
                    <td><input value={d.clave_prod_serv} aria-label={`ClaveProdServ partida ${l.sequence}`} placeholder="8 dígitos" maxLength={8} onChange={(e) => set(l.id, { clave_prod_serv: e.target.value })} /></td>
                    <td><input value={d.clave_unidad} aria-label={`ClaveUnidad partida ${l.sequence}`} placeholder="E48" maxLength={3} onChange={(e) => set(l.id, { clave_unidad: e.target.value })} /></td>
                    <td>
                      <select value={d.retention} aria-label={`Retención partida ${l.sequence}`} onChange={(e) => set(l.id, { retention: e.target.value })}>
                        {cat.retenciones_iva.map((r) => <option key={r.code} value={r.code}>{r.label}</option>)}
                      </select>
                    </td>
                    <td className="num">{d.include && ok ? <Money value={lineAmounts(d.quantity.trim(), l.unit_price, l.tax_rate, '0').importe} /> : '—'}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </fieldset>
      <dl className="totals" data-testid="invoice-preview">
        <div><dt>Subtotal</dt><dd><Money value={totals.subtotal} /></dd></div>
        <div><dt>IVA trasladado</dt><dd><Money value={totals.iva} /></dd></div>
        {isPositive(totals.ret) && <div><dt>IVA retenido</dt><dd><Money value={`-${totals.ret}`} /></dd></div>}
        <div><dt>Total</dt><dd data-testid="preview-total"><Money value={totals.total} currency={inv.currency_id} /></dd></div>
      </dl>
      <p className="muted small">{cat.pendiente} Precio e IVA salen de la OV; el servidor recalcula todo.</p>
      {problems.length > 0 && <ul className="error small">{problems.map((p) => <li key={p}>{p}</li>)}</ul>}
      {error && <p role="alert" className="error">{error}</p>}
      <button type="submit" disabled={create.isPending || problems.length > 0}>Guardar borrador</button>
    </form>
  );
}

export function NewInvoicePage() {
  const { id = '' } = useParams();
  const inv = useInvoiceable(id);
  const cat = useInvoicingCatalogs();
  const can = useCan();
  if (!can.loaded || inv.isPending || cat.isPending) return <p>Cargando…</p>;
  if (inv.isError) return <p role="alert">{errorMessage(inv.error)}</p>;
  if (cat.isError) return <p role="alert">{errorMessage(cat.error)}</p>;
  const i = inv.data;
  const blocked = i.faltantes.length > 0;
  const FALTA: Record<string, string> = {
    rfc: 'RFC del cliente',
    regimen_fiscal: 'régimen fiscal del cliente',
    codigo_postal: 'código postal fiscal del cliente',
    orden_no_confirmada: 'confirmar la orden de venta',
  };
  return (
    <>
      <p><Link to={`/ventas/${i.sales_order_id}`}>← {i.folio}</Link></p>
      <h1>Facturar {i.folio}</h1>
      <PacBanner cat={cat.data} />
      <p>{i.customer.legal_name}</p>
      {!can.bill && <p role="alert">Solo Facturación crea facturas en esta razón social.</p>}
      {blocked && (
        <p role="alert" className="error" data-testid="invoice-blocked">
          Falta: {i.faltantes.map((f) => FALTA[f] ?? f).join(', ')}.
        </p>
      )}
      {can.bill && !blocked && <NewInvoiceForm inv={i} cat={cat.data} />}
      {i.invoices.length > 0 && (
        <>
          <h2>Facturas de esta OV</h2>
          <ul>
            {i.invoices.map((x) => (
              <li key={x.id}>
                <Link to={`/facturas/${x.id}`}>{folioOf(x)}</Link> · {INVOICE_STATUS[x.status]} · <Money value={x.total} />
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

// ---------------------------------------------------------------------
// Detalle
// ---------------------------------------------------------------------
function CancelForm({ d, cat, onDone }: { d: Detail; cat: InvoicingCatalogs; onDone: (m: string | null, e: string | null) => void }) {
  const { cancel } = useInvoiceMutations();
  const substitutes = d.replaced_by.filter((r) => r.status === 'stamped');
  const [motivo, setMotivo] = useState(substitutes.length ? '01' : '02');
  const [replacement, setReplacement] = useState(substitutes[0]?.id ?? '');
  const needsReplacement = motivo === '01';
  return (
    <form
      className="card form-grid"
      aria-label="Cancelar factura"
      onSubmit={(e) => {
        e.preventDefault();
        cancel.mutate(
          { id: d.id, row_version: d.row_version, motivo, replacement_invoice_id: needsReplacement ? replacement : undefined },
          { onSuccess: (r) => onDone(`Factura ${INVOICE_STATUS[r.status].toLowerCase()}.`, null), onError: (err) => onDone(null, errorMessage(err)) },
        );
      }}
    >
      <h2>Cancelar ante el SAT</h2>
      <label>
        Motivo
        <select value={motivo} onChange={(e) => setMotivo(e.target.value)} data-testid="cancel-motivo">
          {cat.motivos_cancelacion.map((m) => <option key={m.code} value={m.code}>{m.code} · {m.label}</option>)}
        </select>
      </label>
      {needsReplacement && (substitutes.length ? (
        <label>
          Factura que la sustituye
          <select value={replacement} onChange={(e) => setReplacement(e.target.value)}>
            {substitutes.map((r) => <option key={r.id} value={r.id}>{folioOf(r)} · {r.cfdi_uuid}</option>)}
          </select>
        </label>
      ) : (
        <p className="error small">Motivo 01: primero crea y timbra la factura que sustituye a esta.</p>
      ))}
      <p className="muted small">
        Con un PAC real, si el total supera $1,000 el receptor tiene 3 días hábiles para aceptar o rechazar (sin respuesta se acepta).
      </p>
      <button type="submit" className="danger" disabled={cancel.isPending || (needsReplacement && !replacement)}>Solicitar cancelación</button>
    </form>
  );
}

export function InvoiceDetail() {
  const { id = '' } = useParams();
  const q = useInvoice(id);
  const cat = useInvoicingCatalogs();
  const can = useCan();
  const { stamp, discard } = useInvoiceMutations();
  const [msg, setMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showCancel, setShowCancel] = useState(false);
  const done = (m: string | null, e: string | null) => {
    setMsg(m);
    setError(e);
    if (m) setShowCancel(false);
  };
  if (q.isPending || !can.loaded) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const d = q.data;
  const hasActivePayments = d.payments.some((p) => p.status === 'active');
  return (
    <>
      <p><Link to="/facturas">← Facturas</Link> · <Link to={`/ventas/${d.sales_order_id}`}>{d.sales_order_folio}</Link>
        {d.project_id && <> · <Link to={`/obras/${d.project_id}`}>{d.project_name}</Link></>}</p>
      <h1>
        Factura {folioOf(d)}{' '}
        <span className={`status inv-${d.status}`} data-testid="invoice-status">{INVOICE_STATUS[d.status]}</span>{' '}
        <StampTag mode={d.stamp_mode} />
      </h1>
      <PacBanner cat={cat.data} />
      {msg && <p role="status">{msg}</p>}
      {error && <p role="alert" className="error">{error}</p>}
      <div className="card">
        <p><strong>{d.receptor_nombre}</strong> · RFC {d.receptor_rfc} · Régimen {d.receptor_regimen} · CP {d.receptor_cp} · Uso {d.uso_cfdi}</p>
        <p className="small">
          {d.metodo_pago} · Forma {d.forma_pago}{d.condiciones_pago ? ` · ${d.condiciones_pago}` : ''}
          {d.cfdi_uuid && <> · UUID <code data-testid="invoice-uuid">{d.cfdi_uuid.toUpperCase()}</code></>}
          {d.issued_at && <> · Emitida {when(d.issued_at)}</>}
        </p>
        {d.replaces && <p className="small">Sustituye a <Link to={`/facturas/${d.replaces.id}`}>{folioOf(d.replaces)}</Link> (relación 04).</p>}
        {d.replaced_by.map((r) => (
          <p key={r.id} className="small">Sustituida por <Link to={`/facturas/${r.id}`}>{folioOf(r)}</Link> ({INVOICE_STATUS[r.status]}).</p>
        ))}
        {d.cancel_motivo && <p className="small">Motivo de cancelación {d.cancel_motivo}{d.cancelled_at ? ` · ${when(d.cancelled_at)}` : ''}</p>}
      </div>
      {can.bill && (
        <div className="actions">
          {d.status === 'draft' && (
            <>
              <button
                disabled={stamp.isPending || !cat.data?.pac_mode}
                onClick={() => stamp.mutate({ id: d.id, row_version: d.row_version }, {
                  onSuccess: (r) => done(`Timbrada ${r.stamp_mode === 'simulado' ? '(SIMULADO, sin validez fiscal)' : ''} con folio ${folioOf(r)}.`, null),
                  onError: (e) => done(null, errorMessage(e)),
                })}
              >
                {cat.data?.pac_mode === 'simulado' ? 'Timbrar (simulado)' : 'Timbrar'}
              </button>
              <button className="ghost" disabled={discard.isPending}
                onClick={() => discard.mutate({ id: d.id, row_version: d.row_version }, { onSuccess: () => done('Borrador descartado.', null), onError: (e) => done(null, errorMessage(e)) })}>
                Descartar borrador
              </button>
            </>
          )}
          {d.status === 'stamped' && (
            <>
              <Link className="button ghost" to={`/ventas/${d.sales_order_id}/facturar?sustituye=${d.id}`}>Crear factura sustituta</Link>
              <button className="danger" disabled={hasActivePayments} title={hasActivePayments ? 'Cancela antes los cobros aplicados' : undefined}
                onClick={() => setShowCancel((v) => !v)}>
                Cancelar…
              </button>
            </>
          )}
        </div>
      )}
      {d.cfdi_uuid && (
        <p>
          <button className="ghost" onClick={() => download(`/api/v1/invoices/${d.id}/xml`).catch((e: unknown) => done(null, errorMessage(e)))}>
            Descargar XML
          </button>
        </p>
      )}
      {showCancel && cat.data && <CancelForm d={d} cat={cat.data} onDone={done} />}
      <div className="table-wrap">
        <table data-testid="invoice-lines">
          <thead>
            <tr>
              <th scope="col">Clave</th><th scope="col">Descripción</th><th scope="col" className="num">Cantidad</th>
              <th scope="col" className="num">Valor unitario</th><th scope="col" className="num">Importe</th><th scope="col" className="num">IVA</th>
            </tr>
          </thead>
          <tbody>
            {d.lines.map((l) => (
              <tr key={l.id}>
                <td>{l.clave_prod_serv} · {l.clave_unidad}</td>
                <td>{l.description}</td>
                <td className="num">{formatQty(l.quantity)} {l.unit}</td>
                <td className="num"><Money value={l.unit_price} /></td>
                <td className="num"><Money value={l.importe} /></td>
                <td className="num"><Money value={l.iva} /></td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr><th colSpan={5} scope="row">Subtotal</th><td className="num"><Money value={d.subtotal} /></td></tr>
            <tr><th colSpan={5} scope="row">IVA trasladado</th><td className="num"><Money value={d.iva_trasladado} /></td></tr>
            {isPositive(d.iva_retenido) && <tr><th colSpan={5} scope="row">IVA retenido</th><td className="num"><Money value={`-${d.iva_retenido}`} /></td></tr>}
            <tr><th colSpan={5} scope="row">Total</th><td className="num" data-testid="invoice-total"><Money value={d.total} currency={d.currency_id} /></td></tr>
            {(d.status === 'stamped' || d.status === 'cancel_pending') && (
              <tr><th colSpan={5} scope="row">Saldo por cobrar</th><td className="num" data-testid="invoice-saldo"><Money value={d.saldo} /></td></tr>
            )}
          </tfoot>
        </table>
      </div>
      {d.payments.length > 0 && (
        <>
          <h2>Cobros aplicados</h2>
          <ul>
            {d.payments.map((p) => (
              <li key={`${p.payment_id}-${p.num_parcialidad}`} className={p.status === 'cancelled' ? 'muted' : undefined}>
                Parcialidad {p.num_parcialidad} · {when(p.paid_at)} · <Money value={p.amount} /> · saldo {formatAmount(p.saldo_insoluto)}
                {p.status === 'cancelled' && ' · cancelado'}
                {p.rep_uuid && ' · con REP'}
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}
