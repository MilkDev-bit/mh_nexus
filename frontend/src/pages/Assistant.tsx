import { useState, type FormEvent } from 'react';
import { errorMessage } from '../api/client';
import {
  useActiveContext,
  useAsk,
  useAssistantStatus,
  useCan,
  useDocumentMutations,
  useDocuments,
  useMembers,
  useProjectMemberMutations,
  useProjectMembers,
  useProjects,
} from '../api/hooks';
import { Role, type AskResponse, type DocumentRow } from '../api/schemas';

const ROLE_LABELS: Record<Role, string> = {
  operations: 'Operaciones',
  hr: 'Recursos humanos',
  sales: 'Ventas',
  billing: 'Facturación',
  purchasing: 'Compras',
  payments: 'Pagos',
  accounting: 'Contabilidad',
  admin: 'Administrador',
};

const STATUS_LABELS: Record<DocumentRow['status'], string> = {
  pending: 'Pendiente',
  indexing: 'Indexando',
  indexed: 'Listo',
  failed: 'Falló',
  archived: 'Archivado',
};

const FLAG_LABELS: Record<string, string> = {
  posible_inyeccion:
    'Un documento recuperado contiene texto que parece una instrucción para el asistente. Se trató solo como dato; revisa la fuente.',
  citas_invalidas_descartadas: 'El modelo citó fragmentos que no se le entregaron; esas citas se descartaron.',
  rechazo_modelo: 'El modelo declinó responder esta consulta.',
};

const MAX_BYTES = 10 * 1024 * 1024;

function StatusBar() {
  const s = useAssistantStatus().data;
  if (!s) return null;
  const sim = s.simulation.answer || s.simulation.embeddings;
  return (
    <div className={`banner${sim ? ' warn' : ''}`} data-testid="assistant-status">
      <strong>{s.simulation.answer ? 'Modo simulado: ' : `Claude (${s.model}) · `}</strong>
      {s.simulation.answer
        ? 'no hay modelo de IA configurado; las respuestas muestran los fragmentos más relevantes. '
        : ''}
      {s.simulation.embeddings
        ? 'Búsqueda por palabras (embeddings simulados, no semánticos). '
        : `Embeddings ${s.embedding_model}. `}
      Caché: {s.cache ? 'Redis' : 'apagada'} · Indexación:{' '}
      {s.indexing === 'celery' ? 'worker Celery' : s.indexing === 'en_linea' ? 'en línea (desarrollo)' : 'sin worker'}
    </div>
  );
}

function Answer({ r }: { r: AskResponse }) {
  return (
    <section className="card" aria-label="Respuesta" data-testid="answer">
      <div className="row-inline">
        {r.simulation.answer && <span className="tag warn">Simulación</span>}
        {r.from_cache && <span className="tag">Desde caché</span>}
        {r.no_information && <span className="tag">Sin información</span>}
        <span className="muted small">{r.retrieved} fragmentos autorizados recuperados</span>
      </div>
      {r.flags.map((f) => (
        <p key={f} role="alert" className="error small">{FLAG_LABELS[f] ?? f}</p>
      ))}
      <p className="answer-text">{r.answer}</p>
      {r.citations.length > 0 && (
        <>
          <h3>Fuentes</h3>
          <ol className="citations">
            {r.citations.map((c) => (
              <li key={c.chunk_id}>
                <strong>[{c.label}] {c.title}</strong> <span className="muted small">· fragmento {c.ordinal + 1}</span>
                <blockquote>{c.excerpt}</blockquote>
              </li>
            ))}
          </ol>
        </>
      )}
    </section>
  );
}

function Ask() {
  const projects = useProjects().data ?? [];
  const ask = useAsk();
  const [q, setQ] = useState('');
  const [project, setProject] = useState('');
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (q.trim().length < 3) return;
    ask.mutate({ question: q.trim(), project_id: project || null });
  };
  return (
    <section aria-labelledby="ask-title">
      <h2 id="ask-title">Preguntar</h2>
      <form onSubmit={submit} className="ask-form">
        <label className="field">
          Pregunta
          <textarea value={q} onChange={(e) => setQ(e.target.value)} rows={3} maxLength={2000}
            placeholder="¿Qué dice la minuta sobre el colado de la losa?" />
        </label>
        <div className="exec-toolbar">
          <label>
            Obra (opcional)
            <select value={project} onChange={(e) => setProject(e.target.value)}>
              <option value="">Todas las que puedo ver</option>
              {projects.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
            </select>
          </label>
          <button type="submit" disabled={ask.isPending || q.trim().length < 3}>
            {ask.isPending ? 'Buscando…' : 'Preguntar'}
          </button>
        </div>
        <p className="muted small">
          Solo busca en documentos de la razón social activa que tu rol y tus obras permiten ver. El asistente no
          modifica nada del ERP.
        </p>
      </form>
      {ask.isError && <p role="alert" className="error">{errorMessage(ask.error)}</p>}
      {ask.data && <Answer r={ask.data} />}
    </section>
  );
}

function readBase64(f: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(String(r.result).split(',')[1] ?? '');
    r.onerror = () => reject(new Error('No se pudo leer el archivo'));
    r.readAsDataURL(f);
  });
}

function Upload() {
  const ctx = useActiveContext().data;
  const projects = useProjects().data ?? [];
  const { upload } = useDocumentMutations();
  const myRoles = (ctx?.roles ?? []) as Role[];
  const [title, setTitle] = useState('');
  const [file, setFile] = useState<File | null>(null);
  const [roles, setRoles] = useState<Role[] | null>(null);
  const [project, setProject] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const chosen = roles ?? myRoles.filter((r) => r !== 'admin');
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    setNotice(null);
    if (!file) return setError('Elige un archivo.');
    if (file.size > MAX_BYTES) return setError('El archivo pesa más de 10 MB.');
    if (chosen.length === 0) return setError('Elige al menos un rol que podrá consultarlo.');
    const content_base64 = await readBase64(file);
    upload.mutate(
      { title: title.trim() || file.name, file_name: file.name, content_base64, project_id: project || null, allowed_roles: chosen },
      {
        onSuccess: (d) => {
          setTitle('');
          setFile(null);
          const input = document.getElementById('doc-file') as HTMLInputElement | null;
          if (input) input.value = '';
          setNotice(d.queued ? 'Documento subido; se está indexando.' : 'Documento subido, pero no hay worker de indexación configurado: quedará pendiente.');
        },
        onError: (er) => setError(errorMessage(er)),
      },
    );
  };
  return (
    <form onSubmit={submit} className="card" aria-label="Subir documento">
      <h3>Subir documento</h3>
      <div className="two-col">
        <label className="field">
          Archivo (.pdf, .txt, .md; máx. 10 MB)
          <input id="doc-file" type="file" accept=".pdf,.txt,.md" onChange={(e) => setFile(e.target.files?.[0] ?? null)} />
        </label>
        <label className="field">
          Título
          <input value={title} onChange={(e) => setTitle(e.target.value)} maxLength={200} placeholder="Minuta de obra 12-dic" />
        </label>
        <label className="field">
          Obra (opcional: solo sus integrantes lo verán)
          <select value={project} onChange={(e) => setProject(e.target.value)}>
            <option value="">Toda la razón social</option>
            {projects.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
          </select>
        </label>
      </div>
      <fieldset className="perm-checks">
        <legend className="small">Roles que podrán consultarlo (admin siempre puede)</legend>
        {Role.options.filter((r) => r !== 'admin').map((r) => (
          <label key={r}>
            <input type="checkbox" checked={chosen.includes(r)}
              onChange={(e) => setRoles(e.target.checked ? [...chosen, r] : chosen.filter((x) => x !== r))} />
            {ROLE_LABELS[r]}
          </label>
        ))}
      </fieldset>
      {error && <p role="alert" className="error">{error}</p>}
      {notice && <p role="status" className="small">{notice}</p>}
      <button type="submit" disabled={upload.isPending}>{upload.isPending ? 'Subiendo…' : 'Subir'}</button>
    </form>
  );
}

function Documents() {
  const docs = useDocuments();
  const can = useCan();
  const { archive, reindex } = useDocumentMutations();
  const [confirming, setConfirming] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (docs.isPending) return <p>Cargando…</p>;
  if (docs.isError) return <p role="alert">{errorMessage(docs.error)}</p>;
  const mine = (d: DocumentRow) => can.admin || d.created_by === can.userId;
  return (
    <section aria-labelledby="docs-title">
      <h2 id="docs-title">Documentos</h2>
      <Upload />
      {error && <p role="alert" className="error">{error}</p>}
      <div className="table-wrap">
        <table data-testid="docs-table">
          <thead>
            <tr>
              <th scope="col">Título</th><th scope="col">Obra</th><th scope="col">Roles</th>
              <th scope="col">Estado</th><th scope="col">Fragmentos</th><th scope="col"><span className="sr-only">Acciones</span></th>
            </tr>
          </thead>
          <tbody>
            {docs.data.length === 0 && (
              <tr><td colSpan={6} className="muted">No hay documentos que puedas ver en esta razón social.</td></tr>
            )}
            {docs.data.map((d) => (
              <tr key={d.id}>
                <td>{d.title}<div className="muted small">{d.file_name}</div></td>
                <td>{d.project_name ?? 'Toda la empresa'}</td>
                <td>{d.allowed_roles.map((r) => <span key={r} className="tag">{ROLE_LABELS[r]}</span>)}</td>
                <td>
                  <span className={`tag${d.status === 'indexed' ? ' ok' : d.status === 'failed' ? ' warn' : ''}`}>{STATUS_LABELS[d.status]}</span>
                  {d.ocr_used && <span className="tag" title="Texto obtenido por OCR: puede tener errores de lectura">OCR</span>}
                  {d.status_detail && <div className={`small ${d.status === 'failed' ? 'error' : 'muted'}`}>{d.status_detail}</div>}
                  {d.embedding_model === 'sim-hash-v1' && <div className="muted small">embeddings simulados</div>}
                </td>
                <td className="num">{d.chunk_count}</td>
                <td>
                  {mine(d) && (d.status === 'failed' || d.status === 'pending') && (
                    <button className="ghost small" onClick={() => reindex.mutate(d.id, { onError: (e) => setError(errorMessage(e)) })}>Reintentar</button>
                  )}
                  {mine(d) && (confirming === d.id ? (
                    <>
                      <button className="ghost danger small" onClick={() => {
                        setConfirming(null);
                        archive.mutate({ id: d.id, row_version: d.row_version }, { onError: (e) => setError(errorMessage(e)) });
                      }}>Confirmar archivo</button>
                      <button className="ghost small" onClick={() => setConfirming(null)}>Cancelar</button>
                    </>
                  ) : (
                    <button className="ghost small" aria-label={`Archivar ${d.title}`} onClick={() => setConfirming(d.id)}>Archivar</button>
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

function ProjectMembers() {
  const projects = useProjects().data ?? [];
  const [project, setProject] = useState('');
  const members = useProjectMembers(project || null);
  const company = useMembers(true).data ?? [];
  const { add, remove } = useProjectMemberMutations(project);
  const [who, setWho] = useState('');
  const [error, setError] = useState<string | null>(null);
  const inProject = new Set((members.data ?? []).map((m) => m.user_id));
  return (
    <section aria-labelledby="pm-title">
      <h2 id="pm-title">Integrantes de obra</h2>
      <p className="muted small">Los documentos ligados a una obra solo los consultan sus integrantes (con el rol permitido) y los administradores.</p>
      <div className="exec-toolbar">
        <label>
          Obra
          <select value={project} onChange={(e) => setProject(e.target.value)}>
            <option value="">Elige una obra</option>
            {projects.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
          </select>
        </label>
        {project && (
          <>
            <label>
              Persona
              <select value={who} onChange={(e) => setWho(e.target.value)}>
                <option value="">Elige</option>
                {company.filter((m) => m.active && (m.roles?.length ?? 0) > 0 && !inProject.has(m.user_id)).map((m) => (
                  <option key={m.user_id} value={m.user_id}>{m.display_name}</option>
                ))}
              </select>
            </label>
            <button disabled={!who || add.isPending} onClick={() => add.mutate(who, {
              onSuccess: () => setWho(''), onError: (e) => setError(errorMessage(e)) })}>Agregar</button>
          </>
        )}
      </div>
      {error && <p role="alert" className="error">{error}</p>}
      {project && (
        <ul className="plain" data-testid="project-members">
          {(members.data ?? []).length === 0 && <li className="muted">Sin integrantes.</li>}
          {(members.data ?? []).map((m) => (
            <li key={m.user_id}>
              {m.display_name} <span className="muted small">{m.email}</span>
              <button className="ghost small" onClick={() => remove.mutate(m.user_id, { onError: (e) => setError(errorMessage(e)) })}>Quitar</button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

export function Assistant() {
  const can = useCan();
  return (
    <>
      <h1>Asistente y documentos</h1>
      <StatusBar />
      <Ask />
      <Documents />
      {can.admin && <ProjectMembers />}
    </>
  );
}
