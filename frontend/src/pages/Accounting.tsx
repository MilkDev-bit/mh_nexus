import { useState, type FormEvent } from 'react';
import {
  useAccountingMutations,
  useAccounts,
  useBankAccounts,
  useBankLines,
  useCandidates,
  useEntries,
  useEntry,
  usePeriods,
  useTrialBalance,
  type LineDraft,
} from '../api/accounting';
import { errorMessage } from '../api/client';
import { useCan } from '../api/hooks';
import type { Account } from '../api/schemas';
import { formatAmount, sub, sum } from '../lib/decimal';

type Tab = 'polizas' | 'catalogo' | 'balanza' | 'bancos';
const KIND = { ingreso: 'Ingreso', egreso: 'Egreso', diario: 'Diario' } as const;
const MONTHS = ['Ene', 'Feb', 'Mar', 'Abr', 'May', 'Jun', 'Jul', 'Ago', 'Sep', 'Oct', 'Nov', 'Dic'];

function today() {
  return new Date().toISOString().slice(0, 10);
}

export function Accounting() {
  const now = new Date();
  const [tab, setTab] = useState<Tab>('polizas');
  const [year, setYear] = useState(now.getFullYear());
  const [month, setMonth] = useState(now.getMonth() + 1);
  const accounts = useAccounts();

  if (accounts.error) return <p className="error">{errorMessage(accounts.error)}</p>;
  return (
    <section className="stack">
      <header className="row wrap">
        <h2>Contabilidad</h2>
        <nav className="tabs" aria-label="Secciones de contabilidad">
          {(['polizas', 'catalogo', 'balanza', 'bancos'] as const).map((t) => (
            <button key={t} type="button" aria-pressed={tab === t} onClick={() => setTab(t)}>
              {{ polizas: 'Pólizas', catalogo: 'Catálogo', balanza: 'Balanza', bancos: 'Bancos' }[t]}
            </button>
          ))}
        </nav>
        {(tab === 'polizas' || tab === 'balanza') && (
          <PeriodPicker year={year} month={month} onChange={(y, m) => (setYear(y), setMonth(m))} />
        )}
      </header>
      {accounts.data?.length === 0 ? (
        <EmptyChart />
      ) : (
        <>
          {tab === 'polizas' && <Entries year={year} month={month} accounts={accounts.data ?? []} />}
          {tab === 'catalogo' && <Chart accounts={accounts.data ?? []} />}
          {tab === 'balanza' && <Trial year={year} month={month} />}
          {tab === 'bancos' && <Banks accounts={accounts.data ?? []} />}
        </>
      )}
    </section>
  );
}

function PeriodPicker({ year, month, onChange }: { year: number; month: number; onChange: (y: number, m: number) => void }) {
  const periods = usePeriods();
  const { closePeriod, reopenPeriod } = useAccountingMutations();
  const can = useCan();
  const closed = periods.data?.some((p) => p.year === year && p.month === month && p.status === 'closed');
  return (
    <div className="row">
      <label>
        Mes
        <select value={month} onChange={(e) => onChange(year, Number(e.target.value))}>
          {MONTHS.map((m, i) => (
            <option key={m} value={i + 1}>{m}</option>
          ))}
        </select>
      </label>
      <label>
        Año
        <input type="number" value={year} min={2000} max={2100} onChange={(e) => onChange(Number(e.target.value), month)} />
      </label>
      <span className={`tag${closed ? ' warn' : ' ok'}`}>{closed ? 'Periodo cerrado' : 'Periodo abierto'}</span>
      {!closed && (
        <button type="button" className="ghost" onClick={() => closePeriod.mutate({ y: year, m: month })}>
          Cerrar periodo
        </button>
      )}
      {closed && can.admin && (
        <button type="button" className="ghost" onClick={() => reopenPeriod.mutate({ y: year, m: month })}>
          Reabrir (admin)
        </button>
      )}
      {(closePeriod.error ?? reopenPeriod.error) && (
        <span className="error">{errorMessage(closePeriod.error ?? reopenPeriod.error)}</span>
      )}
    </div>
  );
}

function EmptyChart() {
  const { loadBase } = useAccountingMutations();
  return (
    <div className="card stack">
      <p>Esta razón social aún no tiene catálogo de cuentas.</p>
      <p className="muted small">
        El catálogo base es una propuesta con código agrupador SAT: revísalo con el contador antes de usarlo.
      </p>
      <button type="button" onClick={() => loadBase.mutate(undefined)} disabled={loadBase.isPending}>
        Cargar catálogo base
      </button>
      {loadBase.error && <p className="error">{errorMessage(loadBase.error)}</p>}
    </div>
  );
}

const postable = (a: Account[]) => a.filter((x) => x.postable && x.active);

function Entries({ year, month, accounts }: { year: number; month: number; accounts: Account[] }) {
  const list = useEntries(year, month);
  const [open, setOpen] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  return (
    <div className="stack">
      <button type="button" onClick={() => setCreating((v) => !v)}>
        {creating ? 'Cancelar' : 'Nueva póliza'}
      </button>
      {creating && <NewEntry accounts={accounts} onDone={(id) => (setCreating(false), setOpen(id))} />}
      {list.error && <p className="error">{errorMessage(list.error)}</p>}
      <table className="card" aria-label="Pólizas">
        <thead>
          <tr><th>Fecha</th><th>Tipo</th><th>Folio</th><th>Concepto</th><th className="num">Importe</th><th>Estado</th></tr>
        </thead>
        <tbody>
          {list.data?.length === 0 && <tr><td colSpan={6} className="muted">Sin pólizas en el periodo.</td></tr>}
          {list.data?.map((e) => (
            <tr key={e.id} onClick={() => setOpen(e.id)} className="clickable">
              <td>{e.entry_date}</td>
              <td>{KIND[e.kind]}</td>
              <td>{e.folio ?? '—'}</td>
              <td>
                <button type="button" className="link" onClick={() => setOpen(e.id)}>{e.concept}</button>
              </td>
              <td className="num">{formatAmount(e.total)}</td>
              <td>
                <span className={`tag${e.status === 'posted' ? ' ok' : ''}`}>
                  {e.status === 'posted' ? (e.reversed_by ? 'Revertida' : 'Contabilizada') : 'Borrador'}
                </span>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {open && <EntryDetail id={open} onClose={() => setOpen(null)} />}
    </div>
  );
}

function NewEntry({ accounts, onDone }: { accounts: Account[]; onDone: (id: string) => void }) {
  const { createEntry } = useAccountingMutations();
  const [kind, setKind] = useState<'ingreso' | 'egreso' | 'diario'>('diario');
  const [date, setDate] = useState(today());
  const [concept, setConcept] = useState('');
  const blank: LineDraft = { account_id: '', debit: '', credit: '' };
  const [lines, setLines] = useState<LineDraft[]>([blank, blank]);
  const ok = (s: string) => /^\d+(\.\d{1,2})?$/.test(s);
  const debits = sum(lines.map((l) => (ok(l.debit) ? l.debit : '0')));
  const credits = sum(lines.map((l) => (ok(l.credit) ? l.credit : '0')));
  const diff = sub(debits, credits);
  const set = (i: number, p: Partial<LineDraft>) => setLines((ls) => ls.map((l, j) => (i === j ? { ...l, ...p } : l)));

  const submit = (e: FormEvent) => {
    e.preventDefault();
    createEntry.mutate(
      {
        kind,
        entry_date: date,
        concept,
        lines: lines
          .filter((l) => l.account_id)
          .map((l) => ({ account_id: l.account_id, debit: l.debit || '0', credit: l.credit || '0' })),
      },
      { onSuccess: (r) => onDone((r as { id: string }).id) },
    );
  };

  return (
    <form className="card stack" onSubmit={submit} aria-label="Nueva póliza">
      <div className="row wrap">
        <label>
          Tipo
          <select value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
            <option value="ingreso">Ingreso</option>
            <option value="egreso">Egreso</option>
            <option value="diario">Diario</option>
          </select>
        </label>
        <label>
          Fecha
          <input type="date" value={date} onChange={(e) => setDate(e.target.value)} required />
        </label>
        <label className="grow">
          Concepto
          <input value={concept} onChange={(e) => setConcept(e.target.value)} maxLength={300} required />
        </label>
      </div>
      <table>
        <thead><tr><th>Cuenta</th><th className="num">Cargo</th><th className="num">Abono</th></tr></thead>
        <tbody>
          {lines.map((l, i) => (
            <tr key={i}>
              <td>
                <select aria-label={`Cuenta renglón ${i + 1}`} value={l.account_id} onChange={(e) => set(i, { account_id: e.target.value })}>
                  <option value="">Elige…</option>
                  {postable(accounts).map((a) => (
                    <option key={a.id} value={a.id}>{a.code} {a.name}</option>
                  ))}
                </select>
              </td>
              <td><input aria-label={`Cargo renglón ${i + 1}`} inputMode="decimal" value={l.debit} onChange={(e) => set(i, { debit: e.target.value, credit: '' })} /></td>
              <td><input aria-label={`Abono renglón ${i + 1}`} inputMode="decimal" value={l.credit} onChange={(e) => set(i, { credit: e.target.value, debit: '' })} /></td>
            </tr>
          ))}
        </tbody>
        <tfoot>
          <tr>
            <td>
              <button type="button" className="ghost" onClick={() => setLines((ls) => [...ls, blank])}>Agregar renglón</button>
            </td>
            <td className="num">{formatAmount(debits)}</td>
            <td className="num">{formatAmount(credits)}</td>
          </tr>
        </tfoot>
      </table>
      <p className={diff === '0' || /^0(\.0+)?$/.test(diff) ? 'muted' : 'error'} aria-live="polite">
        {/^-?0(\.0+)?$/.test(diff) ? 'Cuadra.' : `Diferencia: ${formatAmount(diff)}. Se guarda como borrador; para contabilizar debe cuadrar.`}
      </p>
      <button type="submit" disabled={createEntry.isPending}>Guardar borrador</button>
      {createEntry.error && <p className="error">{errorMessage(createEntry.error)}</p>}
    </form>
  );
}

function EntryDetail({ id, onClose }: { id: string; onClose: () => void }) {
  const e = useEntry(id);
  const { postEntry, deleteEntry, reverseEntry } = useAccountingMutations();
  const [reason, setReason] = useState('');
  const [revDate, setRevDate] = useState(today());
  const err = postEntry.error ?? deleteEntry.error ?? reverseEntry.error;
  if (!e.data) return e.error ? <p className="error">{errorMessage(e.error)}</p> : null;
  const d = e.data;
  return (
    <div className="card stack" aria-label="Detalle de póliza">
      <header className="row">
        <h3>{KIND[d.kind]} {d.folio ?? '(borrador)'} · {d.entry_date}</h3>
        <button type="button" className="ghost" onClick={onClose}>Cerrar</button>
      </header>
      <p>{d.concept}</p>
      <table>
        <thead><tr><th>Cuenta</th><th className="num">Cargo</th><th className="num">Abono</th></tr></thead>
        <tbody>
          {d.lines.map((l) => (
            <tr key={l.line_no}>
              <td>{l.account_code} {l.account_name}</td>
              <td className="num">{l.debit === '0.00' ? '' : formatAmount(l.debit)}</td>
              <td className="num">{l.credit === '0.00' ? '' : formatAmount(l.credit)}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {d.status === 'draft' ? (
        <div className="row">
          <button type="button" onClick={() => postEntry.mutate({ id: d.id, row_version: d.row_version })}>Contabilizar</button>
          <button type="button" className="ghost" onClick={() => deleteEntry.mutate({ id: d.id, row_version: d.row_version }, { onSuccess: onClose })}>
            Borrar borrador
          </button>
        </div>
      ) : (
        !d.reversed_by &&
        !d.reversal_of && (
          <form
            className="row wrap"
            onSubmit={(ev) => {
              ev.preventDefault();
              reverseEntry.mutate({ id: d.id, entry_date: revDate, reason });
            }}
          >
            <label>
              Fecha de reversión
              <input type="date" value={revDate} onChange={(ev) => setRevDate(ev.target.value)} required />
            </label>
            <label className="grow">
              Motivo
              <input value={reason} onChange={(ev) => setReason(ev.target.value)} maxLength={200} required />
            </label>
            <button type="submit">Revertir</button>
          </form>
        )
      )}
      {err && <p className="error">{errorMessage(err)}</p>}
    </div>
  );
}

function Chart({ accounts }: { accounts: Account[] }) {
  const { createAccount } = useAccountingMutations();
  const [f, setF] = useState({ code: '', name: '', nature: 'D' as 'D' | 'A', sat_code: '', parent_code: '' });
  return (
    <div className="stack">
      <form
        className="card row wrap"
        aria-label="Nueva cuenta"
        onSubmit={(e) => {
          e.preventDefault();
          createAccount.mutate(
            { code: f.code, name: f.name, nature: f.nature, sat_code: f.sat_code || null, parent_code: f.parent_code || null },
            { onSuccess: () => setF({ ...f, code: '', name: '', sat_code: '' }) },
          );
        }}
      >
        <label>Código<input value={f.code} onChange={(e) => setF({ ...f, code: e.target.value })} placeholder="102-02" required /></label>
        <label className="grow">Nombre<input value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} required /></label>
        <label>
          Naturaleza
          <select value={f.nature} onChange={(e) => setF({ ...f, nature: e.target.value as 'D' | 'A' })}>
            <option value="D">Deudora</option>
            <option value="A">Acreedora</option>
          </select>
        </label>
        <label>Agrupador SAT<input value={f.sat_code} onChange={(e) => setF({ ...f, sat_code: e.target.value })} placeholder="102.01" /></label>
        <label>Cuenta padre<input value={f.parent_code} onChange={(e) => setF({ ...f, parent_code: e.target.value })} placeholder="102" /></label>
        <button type="submit">Agregar</button>
        {createAccount.error && <p className="error">{errorMessage(createAccount.error)}</p>}
      </form>
      <table className="card" aria-label="Catálogo de cuentas">
        <thead><tr><th>Código</th><th>Nombre</th><th>Naturaleza</th><th>Agrupador SAT</th><th>Tipo</th></tr></thead>
        <tbody>
          {accounts.map((a) => (
            <tr key={a.id} className={a.active ? '' : 'muted'}>
              <td>{a.code}</td>
              <td>{a.postable ? a.name : <strong>{a.name}</strong>}</td>
              <td>{a.nature === 'D' ? 'Deudora' : 'Acreedora'}</td>
              <td>{a.sat_code ?? '—'}</td>
              <td>{a.postable ? 'Detalle' : 'Acumulación'}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Trial({ year, month }: { year: number; month: number }) {
  const tb = useTrialBalance(year, month);
  if (tb.error) return <p className="error">{errorMessage(tb.error)}</p>;
  if (!tb.data) return <p className="muted">Cargando…</p>;
  return (
    <table className="card" aria-label="Balanza de comprobación">
      <thead>
        <tr><th>Cuenta</th><th>Agrupador</th><th className="num">Saldo inicial</th><th className="num">Cargos</th><th className="num">Abonos</th><th className="num">Saldo final</th></tr>
      </thead>
      <tbody>
        {tb.data.rows.length === 0 && <tr><td colSpan={6} className="muted">Sin movimientos contabilizados.</td></tr>}
        {tb.data.rows.map((r) => (
          <tr key={r.account_id}>
            <td>{r.code} {r.name}</td>
            <td>{r.sat_code}</td>
            <td className="num">{formatAmount(r.opening)}</td>
            <td className="num">{formatAmount(r.debits)}</td>
            <td className="num">{formatAmount(r.credits)}</td>
            <td className="num">{formatAmount(r.closing)}</td>
          </tr>
        ))}
      </tbody>
      <tfoot>
        <tr>
          <td colSpan={3}>{tb.data.balanced ? 'Cargos y abonos cuadran.' : 'ATENCIÓN: la balanza no cuadra.'}</td>
          <td className="num">{formatAmount(tb.data.total_debits)}</td>
          <td className="num">{formatAmount(tb.data.total_credits)}</td>
          <td />
        </tr>
      </tfoot>
    </table>
  );
}

function Banks({ accounts }: { accounts: Account[] }) {
  const banks = useBankAccounts();
  const { createBank, importCsv } = useAccountingMutations();
  const [sel, setSel] = useState<string | null>(null);
  const [f, setF] = useState({ name: '', bank_name: '', account_last4: '', ledger_account_id: '' });
  const ledgers = postable(accounts).filter((a) => a.sat_code?.startsWith('102'));
  const bank = banks.data?.find((b) => b.id === sel) ?? null;

  return (
    <div className="stack">
      <table className="card" aria-label="Cuentas bancarias">
        <thead>
          <tr><th>Cuenta</th><th>Contable</th><th className="num">Saldo en libros</th><th className="num">Saldo banco</th><th className="num">Pendientes</th></tr>
        </thead>
        <tbody>
          {banks.data?.length === 0 && <tr><td colSpan={5} className="muted">Sin cuentas bancarias.</td></tr>}
          {banks.data?.map((b) => (
            <tr key={b.id}>
              <td>
                <button type="button" className="link" onClick={() => setSel(b.id)}>
                  {b.name} · {b.bank_name} ****{b.account_last4}
                </button>
              </td>
              <td>{b.ledger_code}</td>
              <td className="num">{formatAmount(b.ledger_balance)}</td>
              <td className="num">{b.statement_balance ? formatAmount(b.statement_balance) : '—'}</td>
              <td className="num">{b.pending_count} ({formatAmount(b.pending_total)})</td>
            </tr>
          ))}
        </tbody>
      </table>
      <form
        className="card row wrap"
        aria-label="Nueva cuenta bancaria"
        onSubmit={(e) => {
          e.preventDefault();
          createBank.mutate(f, { onSuccess: (b) => setSel((b as { id: string }).id) });
        }}
      >
        <label>Nombre<input value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} required /></label>
        <label>Banco<input value={f.bank_name} onChange={(e) => setF({ ...f, bank_name: e.target.value })} required /></label>
        <label>
          Últimos 4 dígitos
          <input value={f.account_last4} onChange={(e) => setF({ ...f, account_last4: e.target.value })} pattern="\d{4}" maxLength={4} required />
        </label>
        <label>
          Cuenta contable
          <select value={f.ledger_account_id} onChange={(e) => setF({ ...f, ledger_account_id: e.target.value })} required>
            <option value="">Elige…</option>
            {ledgers.map((a) => (
              <option key={a.id} value={a.id}>{a.code} {a.name}</option>
            ))}
          </select>
        </label>
        <button type="submit">Agregar cuenta</button>
        {createBank.error && <p className="error">{errorMessage(createBank.error)}</p>}
      </form>
      {bank && (
        <div className="card stack">
          <h3>{bank.name} · ****{bank.account_last4}</h3>
          <label>
            Importar estado de cuenta (CSV: fecha, descripcion, referencia, cargo, abono, saldo)
            <input
              type="file"
              accept=".csv,text/csv"
              onChange={async (e) => {
                const file = e.target.files?.[0];
                if (file) importCsv.mutate({ bank: bank.id, csv: await file.text() });
                e.target.value = '';
              }}
            />
          </label>
          {importCsv.data && (
            <p className="muted" aria-live="polite">
              Importados {importCsv.data.inserted}; ya existían {importCsv.data.duplicates}.
            </p>
          )}
          {importCsv.error && <p className="error">{errorMessage(importCsv.error)}</p>}
          <Reconcile bank={bank.id} accounts={accounts} />
        </div>
      )}
    </div>
  );
}

function Reconcile({ bank, accounts }: { bank: string; accounts: Account[] }) {
  const [status, setStatus] = useState('pending');
  const lines = useBankLines(bank, status);
  const [sel, setSel] = useState<string | null>(null);
  return (
    <div className="stack">
      <label>
        Mostrar
        <select value={status} onChange={(e) => setStatus(e.target.value)}>
          <option value="pending">Pendientes</option>
          <option value="matched">Conciliados</option>
          <option value="ignored">Ignorados</option>
          <option value="">Todos</option>
        </select>
      </label>
      <table aria-label="Movimientos del banco">
        <thead><tr><th>Fecha</th><th>Descripción</th><th>Referencia</th><th className="num">Importe</th><th>Estado</th></tr></thead>
        <tbody>
          {lines.data?.length === 0 && <tr><td colSpan={5} className="muted">Sin movimientos.</td></tr>}
          {lines.data?.map((l) => (
            <tr key={l.id}>
              <td>{l.line_date}</td>
              <td>
                <button type="button" className="link" onClick={() => setSel(l.id)}>{l.description}</button>
              </td>
              <td>{l.reference}</td>
              <td className="num">{formatAmount(l.amount)}</td>
              <td>{l.status === 'matched' ? `Conciliado (${l.matched_folio ?? ''})` : l.status === 'ignored' ? `Ignorado: ${l.ignore_reason}` : 'Pendiente'}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {sel && <LineActions key={sel} line={sel} accounts={accounts} status={lines.data?.find((l) => l.id === sel)?.status ?? 'pending'} />}
    </div>
  );
}

function LineActions({ line, accounts, status }: { line: string; accounts: Account[]; status: string }) {
  const cands = useCandidates(status === 'pending' ? line : null);
  const { matchLine, ignoreLine, reopenLine, entryFromLine } = useAccountingMutations();
  const [counter, setCounter] = useState('');
  const [reason, setReason] = useState('');
  const err = matchLine.error ?? ignoreLine.error ?? reopenLine.error ?? entryFromLine.error;
  if (status !== 'pending') {
    return (
      <div className="row">
        <button type="button" className="ghost" onClick={() => reopenLine.mutate(line)}>Deshacer conciliación</button>
        {err && <p className="error">{errorMessage(err)}</p>}
      </div>
    );
  }
  return (
    <div className="stack" aria-label="Conciliar movimiento">
      <h4>Pólizas que coinciden (mismo importe, ±7 días)</h4>
      {cands.data?.length === 0 && <p className="muted">Ninguna coincide.</p>}
      <ul>
        {cands.data?.map((c) => (
          <li key={`${c.entry_id}-${c.line_no}`}>
            {KIND[c.kind as keyof typeof KIND] ?? c.kind} {c.folio} · {c.entry_date} · {c.concept} · {formatAmount(c.amount)}
            {' '}
            <button type="button" onClick={() => matchLine.mutate({ line, entry_id: c.entry_id, line_no: c.line_no })}>Conciliar</button>
          </li>
        ))}
      </ul>
      <form
        className="row wrap"
        onSubmit={(e) => {
          e.preventDefault();
          entryFromLine.mutate({ line, counter_account_id: counter, concept: null });
        }}
      >
        <label>
          Crear póliza contra la cuenta
          <select value={counter} onChange={(e) => setCounter(e.target.value)} required>
            <option value="">Elige…</option>
            {postable(accounts).map((a) => (
              <option key={a.id} value={a.id}>{a.code} {a.name}</option>
            ))}
          </select>
        </label>
        <button type="submit">Crear y conciliar</button>
      </form>
      <form
        className="row wrap"
        onSubmit={(e) => {
          e.preventDefault();
          ignoreLine.mutate({ line, reason });
        }}
      >
        <label className="grow">
          Motivo para ignorar
          <input value={reason} onChange={(e) => setReason(e.target.value)} maxLength={200} required />
        </label>
        <button type="submit" className="ghost">Ignorar</button>
      </form>
      {err && <p className="error">{errorMessage(err)}</p>}
    </div>
  );
}
