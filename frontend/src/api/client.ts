import type { z } from 'zod';
import { ApiErrorBody } from './schemas';
import { useCompany } from '../stores/company';
import { useSession } from '../stores/session';

const BASE = import.meta.env.VITE_API_BASE_URL ?? '';

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    readonly detail: string | null,
  ) {
    super(detail ?? code);
  }
}

interface Options {
  method?: 'GET' | 'POST' | 'PATCH' | 'DELETE';
  body?: unknown;
  /** Cuerpo crudo con su Content-Type (p. ej. XML de un CFDI). */
  raw?: { body: string; contentType: string };
  /** false para rutas sin empresa activa (selector). */
  company?: boolean;
  /** false para no mandar el token (inicio de sesión). */
  auth?: boolean;
}

/**
 * Llama a la API y valida la respuesta con Zod. La empresa activa se lee del
 * store en el momento de la llamada; las claves de TanStack Query también la
 * incluyen, así que una respuesta nunca se guarda bajo otra empresa.
 */
export async function api<T extends z.ZodType>(path: string, schema: T, opts: Options = {}): Promise<z.infer<T>> {
  const token = useSession.getState().token;
  const companyId = useCompany.getState().companyId;
  const headers: Record<string, string> = {};
  if (token && opts.auth !== false) headers.authorization = `Bearer ${token}`;
  if (opts.company !== false) {
    if (!companyId) throw new ApiError(400, 'sin_empresa_activa', null);
    headers['x-company-id'] = companyId;
  }
  let body: string | null = null;
  if (opts.raw) {
    headers['content-type'] = opts.raw.contentType;
    body = opts.raw.body;
  } else if (opts.body !== undefined) {
    headers['content-type'] = 'application/json';
    body = JSON.stringify(opts.body);
  }
  const res = await fetch(`${BASE}${path}`, { method: opts.method ?? 'GET', headers, body });
  const text = await res.text();
  const json: unknown = text ? JSON.parse(text) : null;
  if (res.status === 204) return schema.parse(null);
  if (!res.ok) {
    const e = ApiErrorBody.safeParse(json);
    throw new ApiError(res.status, e.success ? e.data.error : 'error', e.success ? (e.data.detalle ?? null) : text);
  }
  return schema.parse(json);
}

/** Claves de consulta siempre prefijadas por la empresa. */
export const qk = {
  context: (c: string) => ['company', c, 'context'] as const,
  projects: (c: string) => ['company', c, 'projects'] as const,
  explosion: (c: string, p: string) => ['company', c, 'projects', p, 'explosion'] as const,
  orders: (c: string) => ['company', c, 'orders'] as const,
  order: (c: string, id: string) => ['company', c, 'orders', id] as const,
  customers: (c: string) => ['company', c, 'customers'] as const,
  suppliers: (c: string) => ['company', c, 'suppliers'] as const,
  purchases: (c: string) => ['company', c, 'purchases'] as const,
  purchase: (c: string, id: string) => ['company', c, 'purchases', id] as const,
  execution: (c: string, p: string) => ['company', c, 'projects', p, 'execution'] as const,
  connectorKeys: (c: string) => ['company', c, 'connectors', 'keys'] as const,
  inbox: (c: string, status: string) => ['company', c, 'connectors', 'inbox', status] as const,
  outbox: (c: string) => ['company', c, 'connectors', 'outbox'] as const,
  profitability: (c: string) => ['company', c, 'profitability'] as const,
  profitabilityDetail: (c: string, p: string) => ['company', c, 'profitability', p] as const,
  expenses: (c: string, p: string) => ['company', c, 'projects', p, 'expenses'] as const,
  invoicingCatalogs: (c: string) => ['company', c, 'invoicing', 'catalogs'] as const,
  invoices: (c: string) => ['company', c, 'invoices'] as const,
  invoice: (c: string, id: string) => ['company', c, 'invoices', id] as const,
  invoiceable: (c: string, order: string) => ['company', c, 'orders', order, 'invoiceable'] as const,
  payments: (c: string) => ['company', c, 'payments'] as const,
  members: (c: string) => ['company', c, 'admin', 'users'] as const,
  documents: (c: string) => ['company', c, 'documents'] as const,
  assistantStatus: (c: string) => ['company', c, 'assistant', 'status'] as const,
  projectMembers: (c: string, p: string) => ['company', c, 'projects', p, 'members'] as const,
  conversations: (c: string) => ['company', c, 'conversations'] as const,
  conversationMessages: (c: string, id: string) => ['company', c, 'conversations', id, 'messages'] as const,
  conversationMembers: (c: string, id: string) => ['company', c, 'conversations', id, 'members'] as const,
  people: (c: string) => ['company', c, 'people'] as const,
  accounts: (c: string) => ['company', c, 'accounting', 'accounts'] as const,
  entries: (c: string, y: number, m: number) => ['company', c, 'accounting', 'entries', y, m] as const,
  entry: (c: string, id: string) => ['company', c, 'accounting', 'entry', id] as const,
  trialBalance: (c: string, y: number, m: number) => ['company', c, 'accounting', 'trial', y, m] as const,
  periods: (c: string) => ['company', c, 'accounting', 'periods'] as const,
  bankAccounts: (c: string) => ['company', c, 'accounting', 'banks'] as const,
  bankLines: (c: string, b: string, s: string) => ['company', c, 'accounting', 'banks', b, s] as const,
  candidates: (c: string, l: string) => ['company', c, 'accounting', 'candidates', l] as const,
};

/** URL del WebSocket (mismo origen que la API). */
export function wsUrl(): string {
  if (BASE) return `${BASE.replace(/^http/, 'ws')}/api/v1/ws`;
  return `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/v1/ws`;
}

/**
 * Descarga un archivo autenticado (p. ej. el XML de un CFDI) sin exponer el
 * token en la URL.
 */
export async function download(path: string): Promise<void> {
  const token = useSession.getState().token;
  const companyId = useCompany.getState().companyId;
  if (!companyId) throw new ApiError(400, 'sin_empresa_activa', null);
  const res = await fetch(`${BASE}${path}`, {
    headers: { authorization: `Bearer ${token ?? ''}`, 'x-company-id': companyId },
  });
  if (!res.ok) {
    const e = ApiErrorBody.safeParse(await res.json().catch(() => null));
    throw new ApiError(res.status, e.success ? e.data.error : 'error', e.success ? (e.data.detalle ?? null) : null);
  }
  const name = /filename="([^"]+)"/.exec(res.headers.get('content-disposition') ?? '')?.[1] ?? 'cfdi.xml';
  const url = URL.createObjectURL(await res.blob());
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function errorMessage(e: unknown): string {
  if (e instanceof ApiError) {
    switch (e.status) {
      case 401:
        return 'Tu sesión no es válida o expiró.';
      case 403:
        return 'No tienes permiso para esta acción en la razón social activa.';
      case 404:
        return 'No existe en la razón social activa.';
      case 409:
        return e.detail === 'version_desactualizada'
          ? 'Alguien más modificó este registro. Se recargaron los datos.'
          : `Conflicto: ${e.detail ?? e.code}`;
      case 503:
        return 'Servicio no configurado en el servidor (conectores: llave maestra; facturación: PAC de timbrado).';
      case 413:
        return 'El archivo es demasiado grande.';
      case 429:
        return 'Hiciste demasiadas consultas en un minuto. Espera un momento.';
      case 502:
        return 'El proveedor externo (modelo de IA o embeddings) no respondió. Intenta de nuevo.';
      case 422:
        return `Datos inválidos: ${e.detail ?? e.code}`;
      default:
        return 'Error inesperado del servidor.';
    }
  }
  return e instanceof Error ? e.message : 'Error desconocido';
}
