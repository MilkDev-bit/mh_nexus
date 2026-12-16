import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { z } from 'zod';
import { useCompany } from '../stores/company';
import { api } from './client';
import { OdooBatch, OdooRecord, type OdooModel } from './schemas';

function useC(): string {
  const id = useCompany((s) => s.companyId);
  if (!id) throw new Error('Se requiere razón social activa');
  return id;
}

// Todas las claves cuelgan de la empresa: al cambiar de razón social se purgan.
const key = (c: string, ...rest: string[]) => ['company', c, 'odoo', ...rest];

export function useOdooBatches() {
  const c = useC();
  return useQuery({ queryKey: key(c, 'batches'), queryFn: () => api('/api/v1/odoo/batches', z.array(OdooBatch)) });
}

export function useOdooRecords(batch: string | null, model: OdooModel | '', onlyProblems: boolean) {
  const c = useC();
  return useQuery({
    queryKey: key(c, 'records', batch ?? '', model, String(onlyProblems)),
    enabled: !!batch,
    queryFn: () => {
      const q = new URLSearchParams();
      if (model) q.set('model', model);
      if (onlyProblems) q.set('only_problems', 'true');
      return api(`/api/v1/odoo/batches/${batch}/records?${q.toString()}`, z.array(OdooRecord));
    },
  });
}

/** Obras del paquete (para el selector de enlace). */
export function useOdooStagedProjects(batch: string | null) {
  return useOdooRecords(batch, 'project', false);
}

export type LinkChoice = { model: string; odoo_id: number; project_odoo_id: number | null; project_id: string | null };

export function useOdooMutations() {
  const c = useC();
  const qc = useQueryClient();
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: key(c) });
    void qc.invalidateQueries({ queryKey: ['company', c, 'projects'] });
    void qc.invalidateQueries({ queryKey: ['company', c, 'orders'] });
  };
  return {
    stage: useMutation({
      mutationFn: (json: string) =>
        api('/api/v1/odoo/batches', OdooBatch, {
          method: 'POST',
          raw: { body: json, contentType: 'application/json' },
        }),
      onSettled: refresh,
    }),
    link: useMutation({
      mutationFn: (b: { batch: string } & LinkChoice) => {
        const { batch, ...body } = b;
        return api(`/api/v1/odoo/batches/${batch}/links`, z.null(), { method: 'PATCH', body });
      },
      onSettled: refresh,
    }),
    commit: useMutation({
      mutationFn: (batch: string) => api(`/api/v1/odoo/batches/${batch}/commit`, OdooBatch, { method: 'POST' }),
      onSettled: refresh,
    }),
    discard: useMutation({
      mutationFn: (batch: string) => api(`/api/v1/odoo/batches/${batch}/discard`, OdooBatch, { method: 'POST' }),
      onSettled: refresh,
    }),
  };
}
