import { useState, type ChangeEvent } from 'react';
import { errorMessage } from '../api/client';
import { useProjects } from '../api/hooks';
import { useOdooBatches, useOdooMutations, useOdooRecords, useOdooStagedProjects } from '../api/odoo';
import type { OdooBatch, OdooModel, OdooRecord } from '../api/schemas';

const MAX_PACKAGE = 20 * 1024 * 1024;
const MODEL: Record<OdooModel, string> = {
  partner: 'Contacto',
  project: 'Obra',
  sale_order: 'Orden de venta',
  invoice: 'Factura',
  expense: 'Gasto',
};
const RESULT_LABEL: Record<string, string> = {
  partners: 'Contactos',
  projects: 'Obras',
  sale_orders: 'Órdenes de venta',
  invoices: 'Facturas históricas',
  expenses: 'Gastos históricos',
};
const STATUS = { staged: 'Preparado', committed: 'Importado', discarded: 'Descartado' } as const;
const METHOD: Record<string, string> = {
  campo_proyecto: 'campo de proyecto',
  folio_orden: 'folio de la orden',
  nombre_exacto: 'nombre exacto',
  nombre_parecido: 'nombre parecido',
  manual: 'manual',
};
const LINKABLE: OdooModel[] = ['sale_order', 'invoice', 'expense'];

export function OdooMigration() {
  const batches = useOdooBatches();
  const [sel, setSel] = useState<string | null>(null);
  const batch = batches.data?.find((b) => b.id === sel) ?? null;

  return (
    <section className="stack">
      <header className="stack">
        <h2>Migración de Odoo</h2>
        <p className="muted small">
          Sube el paquete que genera <code>tools/odoo_export.py</code>. Primero se prepara un lote para revisar: nada
          entra a Nexus hasta que confirmes. Las facturas y gastos de Odoo quedan como archivo histórico (conservan su
          UUID del SAT, no se vuelven a timbrar) y no cuentan en la Explosión ni en la rentabilidad.
        </p>
      </header>
      <Uploader onBatch={setSel} />
      {batches.error && <p className="error">{errorMessage(batches.error)}</p>}
      <table className="card" aria-label="Lotes de migración">
        <thead>
          <tr>
            <th>Preparado</th><th>Exportado de Odoo</th><th>Estado</th>
            <th className="num">Contactos</th><th className="num">Obras</th><th className="num">Órdenes</th>
            <th className="num">Facturas</th><th className="num">Gastos</th>
          </tr>
        </thead>
        <tbody>
          {batches.data?.length === 0 && <tr><td colSpan={8} className="muted">Sin lotes.</td></tr>}
          {batches.data?.map((b) => (
            <tr key={b.id} className={`clickable${b.id === sel ? ' selected' : ''}`} onClick={() => setSel(b.id)}>
              <td>
                <button type="button" className="link" onClick={() => setSel(b.id)}>
                  {b.created_at.slice(0, 16).replace('T', ' ')}
                </button>
              </td>
              <td>{b.exported_at ? b.exported_at.slice(0, 10) : '—'}</td>
              <td><span className={`tag ${b.status === 'committed' ? 'ok' : b.status === 'staged' ? 'warn' : ''}`}>{STATUS[b.status]}</span></td>
              <td className="num">{b.counts.partners}</td>
              <td className="num">{b.counts.projects}</td>
              <td className="num">{b.counts.sale_orders}</td>
              <td className="num">{b.counts.invoices}</td>
              <td className="num">{b.counts.expenses}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {batch && <BatchDetail batch={batch} />}
    </section>
  );
}

function Uploader({ onBatch }: { onBatch: (id: string) => void }) {
  const { stage } = useOdooMutations();
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  async function onFile(e: ChangeEvent<HTMLInputElement>) {
    const f = e.target.files?.[0];
    e.target.value = '';
    if (!f) return;
    if (f.size > MAX_PACKAGE) {
      setMsg({ ok: false, text: 'El paquete pasa de 20 MB. Exporta por partes (por fechas).' });
      return;
    }
    setMsg(null);
    try {
      const b = await stage.mutateAsync(await f.text());
      onBatch(b.id);
      setMsg({ ok: true, text: 'Lote preparado. Revisa los enlaces y los problemas antes de importar.' });
    } catch (err) {
      setMsg({ ok: false, text: errorMessage(err) });
    }
  }

  return (
    <div className="card stack">
      <label>
        Paquete de Odoo (JSON)
        <input type="file" accept="application/json,.json" onChange={onFile} disabled={stage.isPending} />
      </label>
      {stage.isPending && <p className="muted">Preparando…</p>}
      {msg && <p className={msg.ok ? 'muted' : 'error'} role="status">{msg.text}</p>}
    </div>
  );
}

function BatchDetail({ batch }: { batch: OdooBatch }) {
  const [model, setModel] = useState<OdooModel | ''>('');
  const [onlyProblems, setOnlyProblems] = useState(false);
  const [reviewed, setReviewed] = useState(false);
  const records = useOdooRecords(batch.id, model, onlyProblems);
  const { commit, discard } = useOdooMutations();
  const [err, setErr] = useState<string | null>(null);
  const staged = batch.status === 'staged';

  async function run(m: typeof commit | typeof discard) {
    setErr(null);
    try {
      await m.mutateAsync(batch.id);
    } catch (e) {
      setErr(errorMessage(e));
    }
  }

  return (
    <section className="card stack" aria-label="Detalle del lote">
      <h3>Lote {STATUS[batch.status].toLowerCase()}</h3>
      {batch.result && (
        <table aria-label="Resultado de la importación">
          <thead><tr><th>Tipo</th><th className="num">Creados</th><th className="num">Ya existían</th><th className="num">Omitidos</th></tr></thead>
          <tbody>
            {Object.entries(batch.result).map(([k, t]) => (
              <tr key={k}>
                <td>{RESULT_LABEL[k] ?? k}</td>
                <td className="num">{t.created ?? 0}</td>
                <td className="num">{t.existing ?? 0}</td>
                <td className="num">{t.skipped ?? 0}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <div className="row wrap">
        <label>
          Tipo de registro
          <select value={model} onChange={(e) => setModel(e.target.value as OdooModel | '')}>
            <option value="">Todos</option>
            {(Object.keys(MODEL) as OdooModel[]).map((m) => <option key={m} value={m}>{MODEL[m]}</option>)}
          </select>
        </label>
        <label className="row-inline">
          <input type="checkbox" checked={onlyProblems} onChange={(e) => setOnlyProblems(e.target.checked)} />
          Solo con problemas
        </label>
      </div>
      {records.error && <p className="error">{errorMessage(records.error)}</p>}
      <table aria-label="Registros del lote">
        <thead>
          <tr><th>Tipo</th><th>Odoo</th><th>Nombre</th><th>Obra enlazada</th><th>Problemas</th>{!staged && <th>Resultado</th>}</tr>
        </thead>
        <tbody>
          {records.data?.length === 0 && <tr><td colSpan={6} className="muted">Sin registros.</td></tr>}
          {records.data?.map((r) => (
            <tr key={`${r.model}:${r.odoo_id}`} className={r.skipped ? 'muted' : undefined}>
              <td>{MODEL[r.model]}</td>
              <td className="num">{r.odoo_id}</td>
              <td>{r.label}</td>
              <td>
                {staged && LINKABLE.includes(r.model) ? (
                  <LinkSelect batch={batch.id} rec={r} />
                ) : (
                  <LinkText rec={r} />
                )}
              </td>
              <td>
                {r.problems.length > 0 && (
                  <ul className="small">{r.problems.map((p) => <li key={p}>{p}</li>)}</ul>
                )}
              </td>
              {!staged && <td>{r.outcome === 'created' ? 'Creado' : r.outcome === 'existing' ? 'Ya existía' : r.outcome ? 'Omitido' : '—'}</td>}
            </tr>
          ))}
        </tbody>
      </table>
      {records.data?.length === 500 && <p className="muted small">Se muestran los primeros 500; usa los filtros.</p>}
      {staged && (
        <div className="row wrap">
          <label className="row-inline">
            <input type="checkbox" checked={reviewed} onChange={(e) => setReviewed(e.target.checked)} />
            Revisé los enlaces de obra y los problemas
          </label>
          <button type="button" disabled={!reviewed || commit.isPending} onClick={() => void run(commit)}>
            Importar a Nexus
          </button>
          <button type="button" className="ghost danger" disabled={discard.isPending} onClick={() => void run(discard)}>
            Descartar lote
          </button>
        </div>
      )}
      {err && <p className="error" role="alert">{err}</p>}
    </section>
  );
}

function LinkText({ rec }: { rec: OdooRecord }) {
  if (!rec.link_project_name) return <span className="muted">—</span>;
  return (
    <span>
      {rec.link_project_name}{' '}
      {rec.link_method && <span className="muted small">({METHOD[rec.link_method] ?? rec.link_method}{rec.link_confidence ? `, ${rec.link_confidence}` : ''})</span>}
    </span>
  );
}

function LinkSelect({ batch, rec }: { batch: string; rec: OdooRecord }) {
  const stagedProjects = useOdooStagedProjects(batch);
  const existing = useProjects();
  const { link } = useOdooMutations();
  const [err, setErr] = useState<string | null>(null);
  const value = rec.link_project_odoo_id !== null ? `s:${rec.link_project_odoo_id}` : rec.link_project_id ? `e:${rec.link_project_id}` : '';

  async function onChange(v: string) {
    setErr(null);
    try {
      await link.mutateAsync({
        batch,
        model: rec.model,
        odoo_id: rec.odoo_id,
        project_odoo_id: v.startsWith('s:') ? Number(v.slice(2)) : null,
        project_id: v.startsWith('e:') ? v.slice(2) : null,
      });
    } catch (e) {
      setErr(errorMessage(e));
    }
  }

  return (
    <span className="stack">
      <select aria-label={`Obra para ${rec.label}`} value={value} disabled={link.isPending} onChange={(e) => void onChange(e.target.value)}>
        <option value="">Sin obra</option>
        <optgroup label="Del paquete de Odoo">
          {stagedProjects.data?.filter((p) => !p.skipped).map((p) => <option key={p.odoo_id} value={`s:${p.odoo_id}`}>{p.label}</option>)}
        </optgroup>
        <optgroup label="Ya en Nexus">
          {existing.data?.map((p) => <option key={p.id} value={`e:${p.id}`}>{p.sales_order_folio ? `${p.sales_order_folio} · ` : ''}{p.name}</option>)}
        </optgroup>
      </select>
      {rec.link_method && rec.link_method !== 'manual' && (
        <span className="muted small">Propuesto por {METHOD[rec.link_method] ?? rec.link_method}{rec.link_confidence ? ` (confianza ${rec.link_confidence})` : ''}</span>
      )}
      {err && <span className="error small">{err}</span>}
    </span>
  );
}
