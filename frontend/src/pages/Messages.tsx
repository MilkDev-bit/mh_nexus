import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { errorMessage } from '../api/client';
import {
  useActiveContext,
  useConversationMembers,
  useConversationMessages,
  useConversations,
  useMessagingMutations,
  usePeople,
  useProjects,
} from '../api/hooks';
import type { Conversation } from '../api/schemas';
import { useRealtimeStatus } from '../lib/realtime';

const KIND_LABEL: Record<Conversation['kind'], string> = { project: 'Obra', group: 'Grupo', direct: 'Directo' };
const STATUS_LABEL = {
  conectando: 'Conectando…',
  en_vivo: 'En vivo',
  reconectando: 'Reconectando…',
  sin_acceso: 'Sin acceso en tiempo real',
} as const;

function time(iso: string) {
  return new Date(iso).toLocaleString('es-MX', { dateStyle: 'short', timeStyle: 'short' });
}

export function Messages() {
  const list = useConversations();
  const status = useRealtimeStatus((s) => s.status);
  const [active, setActive] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  return (
    <section className="messages">
      <aside className="card conv-list">
        <header className="row">
          <h2>Mensajes</h2>
          <span className={`tag${status === 'en_vivo' ? ' ok' : ''}`} aria-live="polite">{STATUS_LABEL[status]}</span>
        </header>
        <button type="button" onClick={() => setCreating((v) => !v)}>
          {creating ? 'Cancelar' : 'Nueva conversación'}
        </button>
        {creating && (
          <NewConversation
            onOpened={(id) => {
              setActive(id);
              setCreating(false);
            }}
          />
        )}
        {list.isLoading && <p className="muted">Cargando…</p>}
        {list.error && <p className="error">{errorMessage(list.error)}</p>}
        {list.data?.length === 0 && <p className="muted">Aún no tienes conversaciones en esta razón social.</p>}
        <ul role="list" aria-label="Conversaciones">
          {list.data?.map((c) => (
            <li key={c.id}>
              <button
                type="button"
                className={`conv${active === c.id ? ' active' : ''}`}
                onClick={() => setActive(c.id)}
              >
                <span>
                  <strong>{c.title}</strong>
                  <span className="muted small"> · {KIND_LABEL[c.kind]}</span>
                </span>
                {c.unread > 0 && (
                  <span className="badge" aria-label={`${c.unread} sin leer`}>
                    {c.unread}
                  </span>
                )}
              </button>
            </li>
          ))}
        </ul>
      </aside>
      {active ? (
        <Thread key={active} conversation={list.data?.find((c) => c.id === active) ?? null} id={active} />
      ) : (
        <div className="card muted">Elige una conversación.</div>
      )}
    </section>
  );
}

function NewConversation({ onOpened }: { onOpened: (id: string) => void }) {
  const ctx = useActiveContext();
  const people = usePeople();
  const projects = useProjects();
  const { open } = useMessagingMutations();
  const [kind, setKind] = useState<'direct' | 'group' | 'project'>('direct');
  const [title, setTitle] = useState('');
  const [selected, setSelected] = useState<string[]>([]);
  const [project, setProject] = useState('');
  const me = ctx.data?.user_id;
  const others = (people.data ?? []).filter((p) => p.active && p.user_id !== me);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const body =
      kind === 'direct'
        ? { kind, user_id: selected[0] ?? '' }
        : kind === 'group'
          ? { kind, title, members: selected }
          : { kind, project_id: project };
    open.mutate(body, { onSuccess: (c) => onOpened(c.id) });
  };

  return (
    <form className="stack" onSubmit={submit} aria-label="Nueva conversación">
      <label>
        Tipo
        <select value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
          <option value="direct">Directo (dos personas)</option>
          <option value="group">Grupo</option>
          <option value="project">Chat de obra</option>
        </select>
      </label>
      {kind === 'group' && (
        <label>
          Título
          <input value={title} onChange={(e) => setTitle(e.target.value)} maxLength={120} required />
        </label>
      )}
      {kind === 'project' ? (
        <label>
          Obra
          <select value={project} onChange={(e) => setProject(e.target.value)} required>
            <option value="">Elige…</option>
            {projects.data?.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
      ) : (
        <fieldset>
          <legend>{kind === 'direct' ? 'Persona' : 'Integrantes'}</legend>
          {others.map((p) => (
            <label key={p.user_id} className="check">
              <input
                type={kind === 'direct' ? 'radio' : 'checkbox'}
                name="people"
                checked={selected.includes(p.user_id)}
                onChange={(e) =>
                  setSelected((s) =>
                    kind === 'direct'
                      ? [p.user_id]
                      : e.target.checked
                        ? [...s, p.user_id]
                        : s.filter((x) => x !== p.user_id),
                  )
                }
              />
              {p.display_name}
            </label>
          ))}
        </fieldset>
      )}
      <button type="submit" disabled={open.isPending}>
        Abrir
      </button>
      {open.error && <p className="error">{errorMessage(open.error)}</p>}
    </form>
  );
}

function Thread({ id, conversation }: { id: string; conversation: Conversation | null }) {
  const ctx = useActiveContext();
  const msgs = useConversationMessages(id);
  const members = useConversationMembers(id);
  const { send, retract, read } = useMessagingMutations();
  const [text, setText] = useState('');
  const bottom = useRef<HTMLDivElement>(null);
  const me = ctx.data?.user_id;
  const ordered = useMemo(() => [...(msgs.data ?? [])].reverse(), [msgs.data]);
  const newest = msgs.data?.[0]?.id;
  const unread = conversation?.unread ?? 0;
  const markRead = read.mutate;

  // Al ver mensajes nuevos de otros, se marcan como leídos.
  useEffect(() => {
    if (newest && unread > 0) markRead(id);
  }, [newest, unread, id, markRead]);
  useEffect(() => {
    void bottom.current?.scrollIntoView({ block: 'end' });
  }, [newest]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const body = text.trim();
    if (!body) return;
    send.mutate({ conversation: id, body, client_id: crypto.randomUUID() }, { onSuccess: () => setText('') });
  };

  return (
    <div className="card thread">
      <header>
        <h3>{conversation?.title ?? 'Conversación'}</h3>
        <p className="muted small">{members.data?.map((m) => m.display_name).join(', ')}</p>
      </header>
      <div className="thread-body" role="log" aria-label="Mensajes" aria-live="polite">
        {msgs.isLoading && <p className="muted">Cargando…</p>}
        {msgs.error && <p className="error">{errorMessage(msgs.error)}</p>}
        {ordered.map((m) => (
          <article key={m.id} className={`msg${m.author_id === me ? ' mine' : ''}${m.retracted ? ' retracted' : ''}`}>
            <div className="small muted">
              {m.author_name} · {time(m.created_at)}
            </div>
            {/* Texto plano: React escapa el contenido; nunca se interpreta como HTML. */}
            <p>{m.body}</p>
            {m.author_id === me && !m.retracted && (
              <button type="button" className="link small" onClick={() => retract.mutate({ id: m.id, conversation: id })}>
                Retirar
              </button>
            )}
          </article>
        ))}
        <div ref={bottom} />
      </div>
      <form className="row" onSubmit={submit}>
        <label className="grow">
          <span className="sr-only">Mensaje</span>
          <textarea
            aria-label="Mensaje"
            value={text}
            maxLength={4000}
            rows={2}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey) {
                e.preventDefault();
                e.currentTarget.form?.requestSubmit();
              }
            }}
          />
        </label>
        <button type="submit" disabled={send.isPending || !text.trim()}>
          Enviar
        </button>
      </form>
      {send.error && <p className="error">{errorMessage(send.error)}</p>}
    </div>
  );
}
