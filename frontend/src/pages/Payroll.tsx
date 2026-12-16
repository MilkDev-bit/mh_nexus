import { useState, type ChangeEvent, type FormEvent } from 'react';
import { Link } from 'react-router';
import { useAccounts } from '../api/accounting';
import { errorMessage } from '../api/client';
import { useCan, useProjects } from '../api/hooks';
import {
  usePayrollLines,
  usePayrollMutations,
  usePayrollReceipts,
  usePayrollRuns,
  useReceiptAllocations,
  useRunAllocations,
  type EntryAccounts,
} from '../api/payroll';
import type { PayrollRun } from '../api/schemas';
import { DECIMAL_RE, cmp, formatAmount, isPositive, sum } from '../lib/decimal';

const TYPE = { O: 'Ordinaria', E: 'Extraordinaria' } as const;
const MAX_FILE = 512 * 1024;

type Outcome = { file: string; ok: boolean; text: string; issues: string[] };

export function Payroll() {
  const can = useCan();
  const runs = usePayrollRuns();
  const [sel, setSel] = useState<string | null>(null);
  const run = runs.data?.find((r) => r.id === sel) ?? null;

  return (
    <section className="stack">
      <header className="stack">
        <h2>Nómina</h2>
        <p className="muted small">
          Se importan los XML de nómina timbrados (CFDI 4.0 con complemento Nómina 1.2), por ejemplo los que
          descargas de CONTPAQi Nóminas. RH reparte a mano las percepciones entre obras; ese reparto entra a la
          rentabilidad por obra como costo de nómina (sin mostrar personas).
        </p>
      </header>
      {can.payroll && <Importer onRun={setSel} />}
      {runs.error && <p className="error">{errorMessage(runs.error)}</p>}
      <table className="card" aria-label="Nóminas">
        <thead>
          <tr>
            <th>Periodo</th><th>Tipo</th><th>Pago</th><th className="num">Recibos</th>
            <th className="num">Percepciones</th><th className="num">Deducciones</th><th className="num">Neto</th>
            <th className="num">Neto CONTPAQi</th><th>Póliza</th>
          </tr>
        </thead>
        <tbody>
          {runs.data?.length === 0 && <tr><td colSpan={9} className="muted">Sin nóminas importadas.</td></tr>}
          {runs.data?.map((r) => (
            <tr key={r.id} className={`clickable${r.id === sel ? ' selected' : ''}`} onClick={() => setSel(r.id)}>
              <td>
                <button type="button" className="link" onClick={() => setSel(r.id)}>
                  {r.period_start} al {r.period_end}
                </button>
              </td>
              <td>{TYPE[r.payroll_type]}</td>
              <td>{r.payment_date}</td>
              <td className="num">{r.receipt_count}</td>
              <td className="num">{formatAmount(r.perceptions)}</td>
              <td className="num">{formatAmount(r.deductions)}</td>
              <td className="num">{formatAmount(r.net)}</td>
              <td className="num"><Control run={r} /></td>
              <td>{r.entry_id ? (r.entry_status === 'posted' ? 'Contabilizada' : 'Borrador') : '—'}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {run && <RunDetail run={run} />}
    </section>
  );
}

function Control({ run }: { run: PayrollRun }) {
  if (run.control_net === null) return <span className="muted">sin capturar</span>;
  const diff = run.control_difference ?? '0';
  const ok = !isPositive(diff) && !diff.startsWith('-');
  return (
    <span className={`tag ${ok ? 'ok' : 'warn'}`}>
      {formatAmount(run.control_net)} {ok ? 'cuadra' : `dif. ${formatAmount(diff)}`}
    </span>
  );
}

function Importer({ onRun }: { onRun: (id: string) => void }) {
  const { importXml } = usePayrollMutations();
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<Outcome[]>([]);

  async function onFiles(e: ChangeEvent<HTMLInputElement>) {
    const files = Array.from(e.target.files ?? []);
    e.target.value = '';
    if (files.length === 0) return;
    setBusy(true);
    const out: Outcome[] = [];
    let lastRun: string | null = null;
    // Uno por uno: cada XML es su propia transacción en el servidor.
    for (const f of files) {
      if (f.size > MAX_FILE) {
        out.push({ file: f.name, ok: false, text: 'archivo demasiado grande', issues: [] });
        continue;
      }
      try {
        const r = await importXml.mutateAsync(await f.text());
        lastRun = r.run_id;
        out.push({
          file: f.name,
          ok: true,
          text: `${r.status === 'imported' ? 'Importado' : 'Ya existía'}: ${r.employee_name}, neto ${formatAmount(r.net)}`,
          issues: r.issues,
        });
      } catch (err) {
        out.push({ file: f.name, ok: false, text: errorMessage(err), issues: [] });
      }
      setResults([...out]);
    }
    setBusy(false);
    if (lastRun) onRun(lastRun);
  }

  const imported = results.filter((r) => r.ok).length;
  return (
    <div className="card stack">
      <label>
        Importar XML de nómina (puedes elegir varios)
        <input type="file" accept=".xml,application/xml,text/xml" multiple disabled={busy} onChange={(e) => void onFiles(e)} />
      </label>
      {results.length > 0 && (
        <div className="stack" aria-live="polite">
          <p className="muted">
            {busy ? 'Importando…' : `Listo: ${imported} de ${results.length} archivos.`}
          </p>
          <ul className="small" aria-label="Resultado de la importación">
            {results.map((r) => (
              <li key={r.file}>
                <strong>{r.file}</strong>: <span className={r.ok ? '' : 'error'}>{r.text}</span>
                {r.issues.length > 0 && <span className="tag warn"> {r.issues.length} observación(es)</span>}
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

function RunDetail({ run }: { run: PayrollRun }) {
  const can = useCan();
  return (
    <div className="card stack" aria-label="Detalle de nómina">
      <h3>
        Nómina {TYPE[run.payroll_type].toLowerCase()} del {run.period_start} al {run.period_end}
      </h3>
      <dl className="row wrap">
        <div><dt>Percepciones</dt><dd>{formatAmount(run.perceptions)}</dd></div>
        <div><dt>Otros pagos</dt><dd>{formatAmount(run.other_payments)}</dd></div>
        <div><dt>ISR retenido</dt><dd>{formatAmount(run.isr_withheld)}</dd></div>
        <div><dt>IMSS retenido</dt><dd>{formatAmount(run.imss_withheld)}</dd></div>
        <div><dt>Deducciones</dt><dd>{formatAmount(run.deductions)}</dd></div>
        <div><dt>Neto</dt><dd><strong>{formatAmount(run.net)}</strong></dd></div>
      </dl>
      {can.payroll && !run.entry_id && <ControlForm run={run} />}
      {(can.payroll || can.accounting) && <RunAllocations run={run} />}
      {can.accounting && <EntryPanel run={run} />}
      {can.payroll && <Receipts run={run} />}
    </div>
  );
}

function ControlForm({ run }: { run: PayrollRun }) {
  const { control } = usePayrollMutations();
  const [v, setV] = useState(run.control_net ?? '');
  const valid = v === '' || DECIMAL_RE.test(v);
  function submit(e: FormEvent) {
    e.preventDefault();
    if (valid) control.mutate({ run: run.id, control_net: v === '' ? null : v });
  }
  return (
    <form className="row wrap" onSubmit={submit}>
      <label>
        Neto total según CONTPAQi (lista de raya)
        <input inputMode="decimal" value={v} onChange={(e) => setV(e.target.value)} aria-invalid={!valid} />
      </label>
      <button type="submit" disabled={!valid || control.isPending}>Guardar neto de control</button>
      {control.error && <span className="error">{errorMessage(control.error)}</span>}
    </form>
  );
}

function Receipts({ run }: { run: PayrollRun }) {
  const list = usePayrollReceipts(run.id, true);
  const [open, setOpen] = useState<string | null>(null);
  return (
    <div className="stack">
      <h4>Recibos</h4>
      {list.error && <p className="error">{errorMessage(list.error)}</p>}
      <table aria-label="Recibos de nómina">
        <thead>
          <tr>
            <th>Trabajador</th><th>RFC</th><th className="num">Días</th><th className="num">Percepciones</th>
            <th className="num">Deducciones</th><th className="num">Neto</th><th className="num">Repartido a obras</th>
            <th>Estado</th><th />
          </tr>
        </thead>
        <tbody>
          {list.data?.map((r) => (
            <tr key={r.id}>
              <td>
                {r.employee_name}
                {r.employee_number && <span className="muted small"> #{r.employee_number}</span>}
                {r.issues.length > 0 && (
                  <ul className="small warn-text">
                    {r.issues.map((i) => <li key={i}>{i}</li>)}
                  </ul>
                )}
              </td>
              <td>{r.employee_rfc}</td>
              <td className="num">{r.days_paid}</td>
              <td className="num">{formatAmount(r.perceptions)}</td>
              <td className="num">{formatAmount(r.deductions)}</td>
              <td className="num">{formatAmount(r.net)}</td>
              <td className="num">
                {r.status === 'active' ? (
                  <span className={`tag ${cmp(r.allocated, r.perceptions) === 0 ? 'ok' : 'warn'}`}>{formatAmount(r.allocated)}</span>
                ) : '—'}
              </td>
              <td>
                {r.status === 'active' ? <span className="tag ok">Vigente</span> : (
                  <span className="tag warn" title={r.cancel_reason ?? ''}>Cancelado</span>
                )}
              </td>
              <td>
                <button type="button" className="link" onClick={() => setOpen(open === r.id ? null : r.id)}>
                  {open === r.id ? 'Ocultar' : 'Conceptos'}
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {open && <ReceiptLines id={open} closed={!!run.entry_id} active={list.data?.find((r) => r.id === open)?.status === 'active'} />}
      {open && list.data?.find((r) => r.id === open)?.status === 'active' && (
        <ReceiptAllocation id={open} perceptions={list.data.find((r) => r.id === open)?.perceptions ?? '0'} />
      )}
    </div>
  );
}

const KIND = { P: 'Percepción', D: 'Deducción', O: 'Otro pago' } as const;

function ReceiptLines({ id, closed, active }: { id: string; closed: boolean; active: boolean }) {
  const lines = usePayrollLines(id);
  const { cancel } = usePayrollMutations();
  const [reason, setReason] = useState('');
  return (
    <div className="stack">
      <table aria-label="Conceptos del recibo">
        <thead>
          <tr><th>Tipo</th><th>Clave SAT</th><th>Concepto</th><th className="num">Gravado</th><th className="num">Exento</th><th className="num">Importe</th></tr>
        </thead>
        <tbody>
          {lines.data?.map((l) => (
            <tr key={l.line_no}>
              <td>{KIND[l.kind]}</td>
              <td>{l.sat_type}</td>
              <td>{l.concept}</td>
              <td className="num">{l.kind === 'P' ? formatAmount(l.taxed) : ''}</td>
              <td className="num">{l.kind === 'P' ? formatAmount(l.exempt) : ''}</td>
              <td className="num">{formatAmount(l.amount)}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {active && !closed && (
        <form
          className="row wrap"
          onSubmit={(e) => {
            e.preventDefault();
            cancel.mutate({ id, reason });
          }}
        >
          <label>
            Motivo (si el CFDI se canceló en CONTPAQi)
            <input value={reason} onChange={(e) => setReason(e.target.value)} minLength={3} maxLength={300} />
          </label>
          <button type="submit" className="ghost" disabled={reason.trim().length < 3 || cancel.isPending}>
            Marcar cancelado
          </button>
          {cancel.error && <span className="error">{errorMessage(cancel.error)}</span>}
        </form>
      )}
    </div>
  );
}

function EntryPanel({ run }: { run: PayrollRun }) {
  const accounts = useAccounts();
  const { entry } = usePayrollMutations();
  const [a, setA] = useState<Record<keyof EntryAccounts, string>>({
    perceptions_account_id: '',
    other_payments_account_id: '',
    isr_account_id: '',
    imss_account_id: '',
    other_deductions_account_id: '',
    net_account_id: '',
  });
  if (run.entry_id) {
    return (
      <p>
        Póliza generada ({run.entry_status === 'posted' ? 'contabilizada' : 'borrador'}). Revísala y contabilízala en{' '}
        <Link to="/contabilidad">Contabilidad</Link>.
      </p>
    );
  }
  const opts = (accounts.data ?? []).filter((x) => x.postable && x.active);
  const field = (k: keyof EntryAccounts, label: string, required: boolean) => (
    <label key={k}>
      {label}
      <select value={a[k]} required={required} onChange={(e) => setA({ ...a, [k]: e.target.value })}>
        <option value="">{required ? 'Elige…' : '(no aplica)'}</option>
        {opts.map((x) => (
          <option key={x.id} value={x.id}>{x.code} {x.name}</option>
        ))}
      </select>
    </label>
  );
  const orNull = (v: string) => (v === '' ? null : v);
  function submit(e: FormEvent) {
    e.preventDefault();
    entry.mutate({
      run: run.id,
      accounts: {
        perceptions_account_id: a.perceptions_account_id,
        other_payments_account_id: orNull(a.other_payments_account_id),
        isr_account_id: orNull(a.isr_account_id),
        imss_account_id: orNull(a.imss_account_id),
        other_deductions_account_id: orNull(a.other_deductions_account_id),
        net_account_id: a.net_account_id,
      },
    });
  }
  return (
    <form className="stack" onSubmit={submit} aria-label="Póliza de nómina">
      <h4>Póliza de nómina</h4>
      <p className="muted small">
        Se crea en borrador: cargo a percepciones y otros pagos; abono a retenciones y al neto. Si el neto sale de
        una cuenta bancaria será póliza de egreso.
      </p>
      {accounts.error && <p className="error">{errorMessage(accounts.error)}</p>}
      <div className="row wrap">
        {field('perceptions_account_id', 'Cargo: sueldos y salarios', true)}
        {field('other_payments_account_id', 'Cargo: otros pagos (subsidio)', false)}
        {field('isr_account_id', 'Abono: ISR retenido', false)}
        {field('imss_account_id', 'Abono: IMSS retenido', false)}
        {field('other_deductions_account_id', 'Abono: otras deducciones', false)}
        {field('net_account_id', 'Abono: neto (banco o por pagar)', true)}
      </div>
      <button type="submit" disabled={entry.isPending}>Generar póliza</button>
      {entry.error && <p className="error">{errorMessage(entry.error)}</p>}
    </form>
  );
}

type Row = { project_id: string; value: string };

function SplitRows({
  rows,
  setRows,
  valueLabel,
}: {
  rows: Row[];
  setRows: (r: Row[]) => void;
  valueLabel: string;
}) {
  const projects = useProjects();
  const set = (i: number, patch: Partial<Row>) => setRows(rows.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  return (
    <div className="stack">
      {rows.map((r, i) => (
        <div className="row wrap" key={i}>
          <label>
            Obra {i + 1}
            <select value={r.project_id} onChange={(e) => set(i, { project_id: e.target.value })}>
              <option value="">Elige…</option>
              {projects.data?.map((p) => (
                <option key={p.id} value={p.id}>{p.sales_order_folio ? `${p.sales_order_folio} · ` : ''}{p.name}</option>
              ))}
            </select>
          </label>
          <label>
            {valueLabel} obra {i + 1}
            <input inputMode="decimal" value={r.value} onChange={(e) => set(i, { value: e.target.value })} aria-invalid={r.value !== '' && !DECIMAL_RE.test(r.value)} />
          </label>
          {rows.length > 1 && (
            <button type="button" className="ghost" onClick={() => setRows(rows.filter((_, j) => j !== i))}>Quitar</button>
          )}
        </div>
      ))}
      <div>
        <button type="button" className="ghost" onClick={() => setRows([...rows, { project_id: '', value: '' }])}>Agregar obra</button>
      </div>
    </div>
  );
}

const rowsValid = (rows: Row[]) =>
  rows.every((r) => r.project_id !== '' && DECIMAL_RE.test(r.value) && isPositive(r.value)) &&
  new Set(rows.map((r) => r.project_id)).size === rows.length;

function RunAllocations({ run }: { run: PayrollRun }) {
  const can = useCan();
  const q = useRunAllocations(run.id);
  const { allocateRun } = usePayrollMutations();
  const [rows, setRows] = useState<Row[]>([{ project_id: '', value: '100' }]);
  const total = sum(rows.filter((r) => DECIMAL_RE.test(r.value)).map((r) => r.value));
  const ok = rowsValid(rows) && cmp(total, '100') <= 0;
  function submit(e: FormEvent) {
    e.preventDefault();
    if (ok) allocateRun.mutate({ run: run.id, splits: rows.map((r) => ({ project_id: r.project_id, percent: r.value })) });
  }
  const d = q.data;
  return (
    <section className="stack" aria-label="Reparto por obra">
      <h4>Reparto por obra</h4>
      <p className="muted small">
        Se reparten las percepciones. Lo repartido entra a la rentabilidad de cada obra como costo de nómina.
      </p>
      {q.error && <p className="error">{errorMessage(q.error)}</p>}
      {d && (
        <table aria-label="Nómina por obra">
          <thead><tr><th>Obra</th><th className="num">Importe</th></tr></thead>
          <tbody>
            {d.projects.map((p) => (
              <tr key={p.project_id}><td>{p.project_name}</td><td className="num">{formatAmount(p.amount)}</td></tr>
            ))}
            <tr>
              <td><strong>Sin repartir</strong></td>
              <td className="num"><span className={`tag ${isPositive(d.unallocated) ? 'warn' : 'ok'}`}>{formatAmount(d.unallocated)}</span></td>
            </tr>
          </tbody>
        </table>
      )}
      {can.payroll && (
        <form className="stack" onSubmit={submit}>
          <strong className="small">Repartir toda la nómina por porcentaje (reemplaza el reparto de cada recibo)</strong>
          <SplitRows rows={rows} setRows={setRows} valueLabel="Porcentaje" />
          <div className="row wrap">
            <span className={cmp(total, '100') > 0 ? 'error' : 'muted'}>Total: {total}%</span>
            <button type="submit" disabled={!ok || allocateRun.isPending}>Repartir nómina</button>
            {allocateRun.error && <span className="error">{errorMessage(allocateRun.error)}</span>}
          </div>
        </form>
      )}
    </section>
  );
}

function ReceiptAllocation({ id, perceptions }: { id: string; perceptions: string }) {
  const q = useReceiptAllocations(id);
  const { setAllocations } = usePayrollMutations();
  const [rows, setRows] = useState<Row[] | null>(null);
  const current: Row[] = rows ?? (q.data?.length ? q.data.map((a) => ({ project_id: a.project_id, value: a.amount })) : [{ project_id: '', value: perceptions }]);
  const total = sum(current.filter((r) => DECIMAL_RE.test(r.value)).map((r) => r.value));
  const ok = rowsValid(current) && cmp(total, perceptions) <= 0;
  function submit(e: FormEvent) {
    e.preventDefault();
    if (ok) {
      setAllocations.mutate(
        { receipt: id, splits: current.map((r) => ({ project_id: r.project_id, amount: r.value })) },
        { onSuccess: () => setRows(null) },
      );
    }
  }
  if (q.isLoading) return null;
  return (
    <form className="card stack" onSubmit={submit} aria-label="Reparto del recibo">
      <strong>Reparto del recibo entre obras (percepciones {formatAmount(perceptions)})</strong>
      <SplitRows rows={current} setRows={setRows} valueLabel="Importe" />
      <div className="row wrap">
        <span className={cmp(total, perceptions) > 0 ? 'error' : 'muted'}>Repartido: {formatAmount(total)}</span>
        <button type="submit" disabled={!ok || setAllocations.isPending}>Guardar reparto del recibo</button>
        {setAllocations.error && <span className="error">{errorMessage(setAllocations.error)}</span>}
      </div>
    </form>
  );
}
