import { useState } from 'react';
import { errorMessage } from '../api/client';
import { useCan, useConnectorKeys, useConnectorMutations, useInbox, useOutbox } from '../api/hooks';
import { SourceSystem, type IssuedKey } from '../api/schemas';

const SOURCE_LABELS: Record<SourceSystem, string> = {
  'contrataciones-mh': 'Contrataciones (RH e inventario)',
  checador: 'Checador',
  mh_soluciones: 'Matrix (mh_soluciones)',
  'capacitaciones-mh': 'Capacitaciones',
};

const INBOX_LABELS: Record<string, string> = {
  pending: 'Pendiente',
  processed: 'Aplicado',
  failed: 'Fallido',
  ignored: 'Solo registro',
};

const fmt = (iso: string | null) => (iso ? new Date(iso).toLocaleString('es-MX') : '—');

/** El secreto se muestra una vez; al cerrarlo se borra de memoria. */
function SecretOnce({ issued, onClose }: { issued: IssuedKey; onClose: () => void }) {
  return (
    <section className="card secret" role="region" aria-label="Secreto nuevo" data-testid="secret-once">
      <h2>Secreto de {SOURCE_LABELS[issued.source_system]}</h2>
      <p className="small">
        Cópialo ahora en las variables de entorno del otro sistema. <strong>No se volverá a mostrar.</strong>
      </p>
      <dl className="kv">
        <dt>X-MH-Key-Id</dt>
        <dd><code data-testid="new-key-id">{issued.key_id}</code></dd>
        <dt>Secreto</dt>
        <dd><code data-testid="new-secret">{issued.secret}</code></dd>
      </dl>
      <button onClick={onClose}>Ya lo guardé</button>
    </section>
  );
}

function Keys() {
  const keys = useConnectorKeys();
  const { create, revoke } = useConnectorMutations();
  const [source, setSource] = useState<SourceSystem>('contrataciones-mh');
  const [confirming, setConfirming] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const issued = create.data;

  if (keys.isPending) return <p>Cargando…</p>;
  if (keys.isError) return <p role="alert">{errorMessage(keys.error)}</p>;
  return (
    <section aria-labelledby="keys-title">
      <h2 id="keys-title">Llaves</h2>
      {error && <p role="alert" className="error">{error}</p>}
      {issued && <SecretOnce issued={issued} onClose={() => create.reset()} />}
      <div className="exec-toolbar">
        <label>
          Sistema
          <select value={source} onChange={(e) => setSource(SourceSystem.parse(e.target.value))}>
            {SourceSystem.options.map((s) => (
              <option key={s} value={s}>{SOURCE_LABELS[s]}</option>
            ))}
          </select>
        </label>
        <button
          disabled={create.isPending}
          onClick={() => {
            setError(null);
            create.mutate(source, { onError: (e) => setError(errorMessage(e)) });
          }}
        >
          Generar llave
        </button>
        <span className="muted small">Una llave vigente por sistema. Para rotar: revoca y genera otra.</span>
      </div>
      <div className="table-wrap">
        <table data-testid="keys-table">
          <thead>
            <tr>
              <th scope="col">Sistema</th><th scope="col">Key-Id</th><th scope="col">Creada</th>
              <th scope="col">Último uso</th><th scope="col">Estado</th><th scope="col"><span className="sr-only">Acciones</span></th>
            </tr>
          </thead>
          <tbody>
            {keys.data.length === 0 && <tr><td colSpan={6} className="muted">Sin llaves.</td></tr>}
            {keys.data.map((k) => (
              <tr key={k.id}>
                <td>{SOURCE_LABELS[k.source_system]}</td>
                <td><code>{k.key_id}</code></td>
                <td>{fmt(k.created_at)}</td>
                <td>{fmt(k.last_used_at)}</td>
                <td>{k.revoked_at ? <span className="tag warn">Revocada</span> : <span className="tag ok">Vigente</span>}</td>
                <td>
                  {!k.revoked_at &&
                    (confirming === k.id ? (
                      <button
                        className="danger"
                        disabled={revoke.isPending}
                        onClick={() =>
                          revoke.mutate(k.id, {
                            onSuccess: () => setConfirming(null),
                            onError: (e) => setError(errorMessage(e)),
                          })
                        }
                      >
                        Confirmar revocación
                      </button>
                    ) : (
                      <button className="ghost" onClick={() => setConfirming(k.id)}>Revocar</button>
                    ))}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

function Inbox() {
  const [status, setStatus] = useState('');
  const q = useInbox(status);
  const { retry } = useConnectorMutations();
  const [msg, setMsg] = useState<string | null>(null);
  return (
    <section aria-labelledby="inbox-title" style={{ marginTop: '1.5rem' }}>
      <div className="row-between">
        <h2 id="inbox-title">Eventos recibidos</h2>
        <label>
          Estado
          <select value={status} onChange={(e) => setStatus(e.target.value)}>
            <option value="">Todos</option>
            {Object.entries(INBOX_LABELS).map(([v, l]) => (
              <option key={v} value={v}>{l}</option>
            ))}
          </select>
        </label>
      </div>
      {msg && <p role="status">{msg}</p>}
      {q.isPending ? (
        <p>Cargando…</p>
      ) : q.isError ? (
        <p role="alert">{errorMessage(q.error)}</p>
      ) : (
        <div className="table-wrap">
          <table data-testid="inbox-table">
            <thead>
              <tr>
                <th scope="col">Recibido</th><th scope="col">Sistema</th><th scope="col">Evento</th>
                <th scope="col">Tipo</th><th scope="col">Estado</th><th scope="col">Detalle</th>
                <th scope="col"><span className="sr-only">Acciones</span></th>
              </tr>
            </thead>
            <tbody>
              {q.data.length === 0 && <tr><td colSpan={7} className="muted">Sin eventos.</td></tr>}
              {q.data.map((e) => (
                <tr key={e.id} data-testid={`inbox-${e.event_id}`}>
                  <td>{fmt(e.received_at)}</td>
                  <td>{SOURCE_LABELS[e.source_system]}</td>
                  <td><code>{e.event_id}</code></td>
                  <td>{e.event_type}</td>
                  <td><span className={`tag ${e.status === 'failed' ? 'warn' : e.status === 'processed' ? 'ok' : ''}`}>{INBOX_LABELS[e.status]}</span></td>
                  <td className="small">{e.last_error ?? (e.attempts > 1 ? `${e.attempts} intentos` : '')}</td>
                  <td>
                    {e.status === 'failed' && (
                      <button
                        className="ghost"
                        disabled={retry.isPending}
                        onClick={() =>
                          retry.mutate(e.id, {
                            onSuccess: (r) => setMsg(r.status === 'processed' ? 'Evento aplicado.' : `Sigue fallando: ${r.error ?? ''}`),
                            onError: (err) => setMsg(errorMessage(err)),
                          })
                        }
                      >
                        Reintentar
                      </button>
                    )}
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

function Outbox() {
  const q = useOutbox();
  if (q.isPending || q.isError) return null;
  return (
    <section aria-labelledby="outbox-title" style={{ marginTop: '1.5rem' }}>
      <h2 id="outbox-title">Eventos publicados</h2>
      <p className="muted small">Se registran en la misma transacción que el cambio. El envío a otros sistemas aún no está activo.</p>
      <ul className="plain" data-testid="outbox">
        {q.data.length === 0 && <li className="muted">Sin eventos.</li>}
        {q.data.map((e) => (
          <li key={e.id}>
            <code>{e.topic}</code> · {String(e.payload.folio ?? e.aggregate_id)} · {fmt(e.created_at)}{' '}
            <span className="tag">{e.status === 'pending' ? 'por enviar' : e.status}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

export function Connectors() {
  const can = useCan();
  if (!can.loaded) return <p>Cargando…</p>;
  if (!can.admin) return <p role="alert">Solo un administrador de la razón social activa gestiona conectores.</p>;
  return (
    <>
      <h1>Conectores</h1>
      <p className="muted small">
        Cada llave pertenece a la razón social activa: lo que firme solo puede tocar datos de esta empresa.
        Los eventos de otros sistemas quedan como registro: la Explosión y la rentabilidad cuentan solo
        compras y gastos capturados en Nexus.
      </p>
      <Keys />
      <Inbox />
      <Outbox />
    </>
  );
}
