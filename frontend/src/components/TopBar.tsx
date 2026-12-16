import { useEffect } from 'react';
import { NavLink } from 'react-router';
import { useQueryClient } from '@tanstack/react-query';
import { z } from 'zod';
import { api } from '../api/client';
import { useCan, useMe, useMyCompanies } from '../api/hooks';
import { useOperational } from '../stores/operational';
import { useSwitchCompany } from '../lib/switchCompany';
import { useCompany } from '../stores/company';
import { useSession } from '../stores/session';
import { useUi, type Theme } from '../stores/ui';

export function TopBar() {
  const token = useSession((s) => s.token);
  const companies = useMyCompanies(!!token);
  const { companyId, set } = useCompany();
  const switchTo = useSwitchCompany();
  const { theme, setTheme } = useUi();
  const active = companies.data?.find((c) => c.id === companyId);
  const me = useMe(!!token);
  const qc = useQueryClient();
  // Salir: revoca el token en el servidor y purga caché, stores y empresa.
  const logout = async () => {
    await api('/api/v1/auth/logout', z.null(), { method: 'POST', company: false }).catch(() => undefined);
    qc.cancelQueries();
    qc.clear();
    useOperational.getState().reset();
    set(null, null);
    useSession.getState().setToken(null);
  };

  // Si la empresa guardada ya no es accesible (membresía revocada), se limpia.
  useEffect(() => {
    if (companies.data && companyId && !active) set(null, null);
    if (active) set(active.id, active.badge_color);
  }, [companies.data, companyId, active, set]);

  return (
    <header className="topbar glass" style={{ ['--badge' as string]: active?.badge_color ?? 'var(--muted)' }}>
      <strong className="brand">MH Nexus</strong>
      <nav aria-label="Módulos">
        <NavLink to="/obras">Obras</NavLink>
        <NavLink to="/ventas">Ventas</NavLink>
        <NavLink to="/compras">Compras</NavLink>
        <NavLink to="/asistente">Asistente</NavLink>
        <NavLink to="/mensajes">Mensajes</NavLink>
        {companyId && <AdminLinks key={companyId} />}
      </nav>
      <label className="company-select" data-testid="company-selector">
        <span className="badge-dot" aria-hidden />
        <span className="sr-only">Razón social activa</span>
        <select
          value={companyId ?? ''}
          onChange={(e) => {
            const c = companies.data?.find((x) => x.id === e.target.value);
            if (c) switchTo(c.id, c.badge_color);
          }}
        >
          {!companyId && <option value="">Elige razón social…</option>}
          {companies.data?.map((c) => (
            <option key={c.id} value={c.id}>
              {c.legal_name} · {c.rfc}
            </option>
          ))}
        </select>
      </label>
      {active && (
        <span className="rfc-pill" data-testid="active-rfc">
          RFC {active.rfc}
        </span>
      )}
      <span className="user-menu">
        {me.data && (
          <span className="small muted" data-testid="me-name" title={me.data.email}>
            {me.data.display_name}
            {me.data.mfa_enrolled && me.data.recovery_codes_left <= 3 && (
              <span className="tag warn">
                {' '}Te quedan {me.data.recovery_codes_left} códigos de recuperación
              </span>
            )}
          </span>
        )}
        <button className="ghost" onClick={() => void logout()}>Salir</button>
      </span>
      <select aria-label="Tema" value={theme} onChange={(e) => setTheme(e.target.value as Theme)}>
        <option value="dark">Oscuro</option>
        <option value="light">Claro</option>
        <option value="contrast">Alto contraste</option>
      </select>
    </header>
  );
}

/** Enlaces según permisos de la empresa activa (el servidor decide igual). */
function AdminLinks() {
  const can = useCan();
  return (
    <>
      {can.readInvoices && <NavLink to="/facturas">Facturas</NavLink>}
      {can.collect && <NavLink to="/cobranza">Cobranza</NavLink>}
      {can.accounting && <NavLink to="/contabilidad">Contabilidad</NavLink>}
      {(can.payroll || can.accounting) && <NavLink to="/nomina">Nómina</NavLink>}
      {can.seeProfitability && <NavLink to="/rentabilidad">Rentabilidad</NavLink>}
      {can.admin && <NavLink to="/usuarios">Usuarios</NavLink>}
      {can.admin && <NavLink to="/conectores">Conectores</NavLink>}
      {can.admin && <NavLink to="/migracion-odoo">Migración Odoo</NavLink>}
    </>
  );
}
