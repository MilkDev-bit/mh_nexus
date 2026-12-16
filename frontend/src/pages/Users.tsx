import { useState, type FormEvent } from 'react';
import { errorMessage } from '../api/client';
import { useCan, useMemberMutations, useMembers } from '../api/hooks';
import { Permission, Role, type CreatedUser } from '../api/schemas';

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

const PERM_LABELS: Record<Permission, string> = {
  CAN_VIEW_PROFITABILITY: 'Ver rentabilidad',
  CAN_VIEW_GROUP_CONSOLIDATION: 'Ver consolidado del grupo',
  CAN_MANAGE_CSD: 'Gestionar CSD',
  CAN_AUTHORIZE_PAYMENTS: 'Autorizar pagos',
};

/** La contraseña temporal se muestra una vez; al cerrarla se borra de memoria. */
function TemporaryOnce({ out, email, onClose }: { out: CreatedUser; email: string; onClose: () => void }) {
  return (
    <section className="card secret" role="region" aria-label="Cuenta creada" data-testid="temp-once">
      {out.temporary_password ? (
        <>
          <h2>Cuenta creada</h2>
          <p className="small">
            Entrega esta contraseña temporal a <strong>{email}</strong> por un canal seguro (en persona o por teléfono, no por
            el mismo correo). Al entrar deberá cambiarla y activar su app autenticadora. <strong>No se volverá a mostrar.</strong>
          </p>
          <code data-testid="temp-password" className="secret-text">{out.temporary_password}</code>
        </>
      ) : (
        <>
          <h2>Membresía agregada</h2>
          <p className="small">
            {email} ya tenía cuenta en otra razón social: se le agregó el rol aquí y entra con su contraseña y su app de siempre.
          </p>
        </>
      )}
      <button onClick={onClose}>Entendido</button>
    </section>
  );
}

function NewUserForm() {
  const { create } = useMemberMutations();
  const [email, setEmail] = useState('');
  const [name, setName] = useState('');
  const [role, setRole] = useState<Role>('operations');
  const [perms, setPerms] = useState<Permission[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [shownFor, setShownFor] = useState('');
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    create.mutate(
      { email: email.trim(), display_name: name.trim(), role, permissions: perms },
      {
        onSuccess: () => {
          setShownFor(email.trim());
          setEmail('');
          setName('');
          setPerms([]);
        },
        onError: (err) => setError(errorMessage(err)),
      },
    );
  };
  return (
    <section aria-labelledby="new-user-title" className="card" style={{ marginBottom: '1rem' }}>
      <h2 id="new-user-title">Dar de alta o agregar persona</h2>
      {create.data && <TemporaryOnce out={create.data} email={shownFor} onClose={() => create.reset()} />}
      <form onSubmit={submit} className="exec-toolbar" aria-label="Alta de usuario">
        <label>
          Correo
          <input type="email" value={email} onChange={(e) => setEmail(e.target.value)} required />
        </label>
        <label>
          Nombre
          <input value={name} onChange={(e) => setName(e.target.value)} minLength={2} maxLength={120} required />
        </label>
        <label>
          Rol
          <select value={role} onChange={(e) => setRole(Role.parse(e.target.value))}>
            {Role.options.map((r) => (
              <option key={r} value={r}>{ROLE_LABELS[r]}</option>
            ))}
          </select>
        </label>
        <fieldset className="perm-checks">
          <legend className="sr-only">Permisos adicionales</legend>
          {Permission.options.map((p) => (
            <label key={p} className="small">
              <input
                type="checkbox"
                checked={perms.includes(p)}
                onChange={(e) => setPerms(e.target.checked ? [...perms, p] : perms.filter((x) => x !== p))}
              />
              {PERM_LABELS[p]}
            </label>
          ))}
        </fieldset>
        <button type="submit" disabled={create.isPending}>Agregar</button>
      </form>
      {error && <p role="alert" className="error">{error}</p>}
      <p className="small muted">
        Solo afecta a la razón social activa. Si el correo ya existe en otra razón social, se agrega la membresía sin tocar su
        contraseña ni su segundo factor.
      </p>
    </section>
  );
}

export function Users() {
  const can = useCan();
  const members = useMembers(can.admin);
  const { revoke } = useMemberMutations();
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);

  if (!can.loaded) return <p>Cargando…</p>;
  if (!can.admin) return <p role="alert">Solo un administrador de la razón social activa gestiona usuarios.</p>;
  return (
    <>
      <h1>Usuarios</h1>
      <NewUserForm />
      {error && <p role="alert" className="error">{error}</p>}
      {members.isPending ? (
        <p>Cargando…</p>
      ) : members.isError ? (
        <p role="alert">{errorMessage(members.error)}</p>
      ) : (
        <div className="table-wrap">
          <table data-testid="members-table">
            <thead>
              <tr>
                <th scope="col">Nombre</th><th scope="col">Correo</th><th scope="col">Roles vigentes</th>
                <th scope="col">Permisos</th><th scope="col">Acceso</th>
              </tr>
            </thead>
            <tbody>
              {members.data.map((m) => (
                <tr key={m.user_id}>
                  <td>{m.display_name}</td>
                  <td>{m.email}</td>
                  <td>
                    {(m.roles ?? []).length === 0 && <span className="muted">Sin rol (revocado)</span>}
                    {(m.roles ?? []).map((r) => {
                      const id = `${m.user_id}:${r}`;
                      return (
                        <span key={r} className="row-inline" style={{ marginRight: '0.5rem' }}>
                          <span className="tag">{ROLE_LABELS[r]}</span>
                          {r !== 'admin' || m.user_id !== can.userId ? (
                            confirming === id ? (
                              <button
                                className="danger"
                                disabled={revoke.isPending}
                                onClick={() =>
                                  revoke.mutate(
                                    { user: m.user_id, role: r },
                                    { onSuccess: () => setConfirming(null), onError: (e) => setError(errorMessage(e)) },
                                  )
                                }
                              >
                                Confirmar
                              </button>
                            ) : (
                              <button className="ghost" aria-label={`Quitar ${ROLE_LABELS[r]} a ${m.display_name}`} onClick={() => setConfirming(id)}>
                                Quitar
                              </button>
                            )
                          ) : null}
                        </span>
                      );
                    })}
                  </td>
                  <td className="small">{(m.permissions ?? []).map((p) => PERM_LABELS[p]).join(', ') || '—'}</td>
                  <td>
                    {m.locked ? (
                      <span className="tag warn">Bloqueada 15 min</span>
                    ) : m.must_change_password ? (
                      <span className="tag">Pendiente de primer acceso</span>
                    ) : m.mfa_enrolled ? (
                      <span className="tag ok">Con MFA</span>
                    ) : (
                      <span className="tag warn">Sin MFA</span>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );
}
