import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { z } from 'zod';
import { api, qk } from './client';
import {
  ChatMessage,
  Conversation,
  Person,
  ActiveContext,
  AskResponse,
  AssistantStatus,
  DocumentRow,
  ProjectMember,
  UploadedDocument,
  CompanyBadge,
  CreatedUser,
  Member,
  Profile,
  ConnectorKey,
  InboxEvent,
  IssuedKey,
  OutboxEvent,
  Receipt,
  type SourceSystem,
  Execution,
  Expense,
  Profitability,
  ProfitabilityDetail,
  InvoiceDetail,
  InvoiceSummary,
  Invoiceable,
  InvoicingCatalogs,
  Payment,
  PaymentList,
  type ExpenseCategory,
  Explosion,
  IdResponse,
  Order,
  OrderSummary,
  Party,
  ProjectRow,
  PoSummary,
  PurchaseOrder,
  SupplierInvoice,
  VersionResponse,
  type Permission,
  type Role,
  type Stage,
} from './schemas';
import { useCompany } from '../stores/company';

function useCompanyId(): string {
  const id = useCompany((s) => s.companyId);
  if (!id) throw new Error('Se requiere razón social activa');
  return id;
}

export const useMyCompanies = (enabled: boolean) =>
  useQuery({
    queryKey: ['me', 'companies'],
    queryFn: () => api('/api/v1/me/companies', z.array(CompanyBadge), { company: false }),
    enabled,
  });

export function useActiveContext() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.context(c), queryFn: () => api('/api/v1/context', ActiveContext) });
}

/** Permisos de la empresa activa, para mostrar/ocultar UI (el servidor decide). */
export function useCan() {
  const ctx = useActiveContext().data;
  const roles = new Set<Role>(ctx?.roles ?? []);
  const perms = new Set<Permission>(ctx?.permissions ?? []);
  const any = (...r: Role[]) => roles.has('admin') || r.some((x) => roles.has(x));
  return {
    loaded: !!ctx,
    moveKanban: any('operations'),
    editQuantities: any('operations', 'purchasing'),
    editCosts: any('purchasing'),
    sell: any('sales'),
    seeCosts: any('purchasing') || perms.has('CAN_VIEW_PROFITABILITY'),
    buy: any('purchasing'),
    readPurchases: any('purchasing', 'payments', 'billing'),
    seeExecution: any('operations', 'purchasing', 'sales'),
    admin: roles.has('admin'),
    seeProfitability: roles.has('admin') || perms.has('CAN_VIEW_PROFITABILITY'),
    writeExpenses: any('purchasing', 'payments'),
    bill: any('billing'),
    collect: any('billing', 'payments'),
    readInvoices: any('billing', 'payments', 'sales'),
    accounting: any('accounting'),
    payroll: any('hr'),
    userId: ctx?.user_id ?? null,
  };
}

export function useProjects() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.projects(c), queryFn: () => api('/api/v1/projects', z.array(ProjectRow)) });
}

export function useMoveStage() {
  const c = useCompanyId();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (v: { id: string; stage: Stage; row_version: number }) =>
      api(`/api/v1/projects/${v.id}/stage`, VersionResponse, {
        method: 'PATCH',
        body: { stage: v.stage, row_version: v.row_version },
      }),
    onMutate: async (v) => {
      await qc.cancelQueries({ queryKey: qk.projects(c) });
      const prev = qc.getQueryData<ProjectRow[]>(qk.projects(c));
      qc.setQueryData<ProjectRow[]>(qk.projects(c), (rows) =>
        rows?.map((p) => (p.id === v.id ? { ...p, stage: v.stage } : p)),
      );
      return { prev };
    },
    onError: (_e, _v, ctx) => {
      if (ctx?.prev) qc.setQueryData(qk.projects(c), ctx.prev);
    },
    onSettled: () => qc.invalidateQueries({ queryKey: qk.projects(c) }),
  });
}

export function useCreateProject() {
  const c = useCompanyId();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: { name: string; sales_order_id: string; stage: Stage }) =>
      api('/api/v1/projects', IdResponse, { method: 'POST', body: b }),
    onSuccess: () => qc.invalidateQueries({ queryKey: qk.projects(c) }),
  });
}

export function useExplosion(projectId: string) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.explosion(c, projectId),
    queryFn: () => api(`/api/v1/projects/${projectId}/budget-lines`, Explosion),
  });
}

export function useBudgetMutations(projectId: string) {
  const c = useCompanyId();
  const qc = useQueryClient();
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: qk.explosion(c, projectId) });
    void qc.invalidateQueries({ queryKey: qk.execution(c, projectId) });
    void qc.invalidateQueries({ queryKey: qk.projects(c) });
  };
  const add = useMutation({
    mutationFn: (b: { description: string; unit: string; quantity: string; unit_cost?: string }) =>
      api(`/api/v1/projects/${projectId}/budget-lines`, IdResponse, { method: 'POST', body: b }),
    onSettled: refresh,
  });
  const patch = useMutation({
    mutationFn: (b: { line: string; row_version: number; quantity?: string; unit_cost?: string }) => {
      const { line, ...body } = b;
      return api(`/api/v1/projects/${projectId}/budget-lines/${line}`, VersionResponse, { method: 'PATCH', body });
    },
    onSettled: refresh,
  });
  const remove = useMutation({
    mutationFn: (b: { line: string; row_version: number }) =>
      api(`/api/v1/projects/${projectId}/budget-lines/${b.line}?row_version=${b.row_version}`, z.null(), {
        method: 'DELETE',
      }),
    onSettled: refresh,
  });
  return { add, patch, remove };
}

export function useOrders() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.orders(c), queryFn: () => api('/api/v1/sales/orders', z.array(OrderSummary)) });
}

export function useOrder(id: string) {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.order(c, id), queryFn: () => api(`/api/v1/sales/orders/${id}`, Order) });
}

export function useCustomers() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.customers(c), queryFn: () => api('/api/v1/parties', z.array(Party)) });
}

export interface QuotationInput {
  customer_id: string;
  nombre_proyecto_obra: string;
  folio_oc_cliente?: string;
  lines: { description: string; quantity: string; unit_price: string }[];
}

export function useCreateQuotation() {
  const c = useCompanyId();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: QuotationInput) => api('/api/v1/sales/orders', Order, { method: 'POST', body: b }),
    onSuccess: () => qc.invalidateQueries({ queryKey: qk.orders(c) }),
  });
}

export function useOrderAction(id: string) {
  const c = useCompanyId();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: { action: 'send' | 'confirm' | 'cancel' | 'reopen'; row_version: number }) =>
      api(`/api/v1/sales/orders/${id}/actions`, Order, { method: 'POST', body: b }),
    onSuccess: (o) => qc.setQueryData(qk.order(c, id), o),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: qk.order(c, id) });
      void qc.invalidateQueries({ queryKey: qk.orders(c) });
    },
  });
}

// ---- Compras ----

export function useSuppliers() {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.suppliers(c),
    queryFn: () => api('/api/v1/parties?kind=supplier', z.array(Party)),
  });
}

export function usePurchaseOrders() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.purchases(c), queryFn: () => api('/api/v1/purchases/orders', z.array(PoSummary)) });
}

export function usePurchaseOrder(id: string) {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.purchase(c, id), queryFn: () => api(`/api/v1/purchases/orders/${id}`, PurchaseOrder) });
}

export function useExecution(projectId: string, enabled: boolean) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.execution(c, projectId),
    queryFn: () => api(`/api/v1/projects/${projectId}/execution`, Execution),
    enabled,
  });
}

export function useRequisition(projectId: string) {
  const c = useCompanyId();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: { supplier_id: string }) =>
      api(`/api/v1/projects/${projectId}/requisitions`, PurchaseOrder, { method: 'POST', body: b }),
    onSuccess: (po) => {
      qc.setQueryData(qk.purchase(c, po.id), po);
      void qc.invalidateQueries({ queryKey: qk.purchases(c) });
      void qc.invalidateQueries({ queryKey: qk.execution(c, projectId) });
    },
  });
}

/** Mutaciones de una OC; cada una refresca la OC, el listado y la ejecución de su obra. */
export function usePurchaseMutations(id: string, projectId: string | null) {
  const c = useCompanyId();
  const qc = useQueryClient();
  const settle = () => {
    void qc.invalidateQueries({ queryKey: qk.purchase(c, id) });
    void qc.invalidateQueries({ queryKey: qk.purchases(c) });
    if (projectId) void qc.invalidateQueries({ queryKey: qk.execution(c, projectId) });
  };
  const action = useMutation({
    mutationFn: (b: { action: 'approve' | 'cancel'; row_version: number }) =>
      api(`/api/v1/purchases/orders/${id}/actions`, PurchaseOrder, { method: 'POST', body: b }),
    onSuccess: (po) => qc.setQueryData(qk.purchase(c, id), po),
    onSettled: settle,
  });
  const receive = useMutation({
    mutationFn: (lines: { line_id: string; quantity: string }[]) =>
      api(`/api/v1/purchases/orders/${id}/receipts`, PurchaseOrder, { method: 'POST', body: { lines } }),
    onSuccess: (po) => qc.setQueryData(qk.purchase(c, id), po),
    onSettled: settle,
  });
  const invoice = useMutation({
    mutationFn: (xml: string) =>
      api(`/api/v1/purchases/orders/${id}/invoices`, SupplierInvoice, {
        method: 'POST',
        raw: { body: xml, contentType: 'application/xml' },
      }),
    onSettled: settle,
  });
  return { action, receive, invoice };
}

// ---- Conectores (admin) ----

export function useConnectorKeys() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.connectorKeys(c), queryFn: () => api('/api/v1/connectors/keys', z.array(ConnectorKey)) });
}

export function useInbox(status: string) {
  const c = useCompanyId();
  const q = status ? `?status=${encodeURIComponent(status)}` : '';
  return useQuery({ queryKey: qk.inbox(c, status), queryFn: () => api(`/api/v1/connectors/inbox${q}`, z.array(InboxEvent)) });
}

export function useOutbox() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.outbox(c), queryFn: () => api('/api/v1/connectors/outbox', z.array(OutboxEvent)) });
}

export function useConnectorMutations() {
  const c = useCompanyId();
  const qc = useQueryClient();
  const keys = () => qc.invalidateQueries({ queryKey: qk.connectorKeys(c) });
  const create = useMutation({
    mutationFn: (source_system: SourceSystem) =>
      api('/api/v1/connectors/keys', IssuedKey, { method: 'POST', body: { source_system } }),
    onSettled: keys,
  });
  const revoke = useMutation({
    mutationFn: (id: string) => api(`/api/v1/connectors/keys/${id}/revoke`, ConnectorKey, { method: 'POST' }),
    onSettled: keys,
  });
  const retry = useMutation({
    mutationFn: (id: string) => api(`/api/v1/connectors/inbox/${id}/retry`, Receipt, { method: 'POST' }),
    onSettled: () => qc.invalidateQueries({ queryKey: ['company', c, 'connectors', 'inbox'] }),
  });
  return { create, revoke, retry };
}

// ---- Rentabilidad y gastos de obra ----

export function useProfitability(enabled: boolean) {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.profitability(c), queryFn: () => api('/api/v1/profitability', Profitability), enabled });
}

export function useProfitabilityDetail(projectId: string, enabled: boolean) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.profitabilityDetail(c, projectId),
    queryFn: () => api(`/api/v1/projects/${projectId}/profitability`, ProfitabilityDetail),
    enabled,
  });
}

export function useExpenses(projectId: string, enabled: boolean) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.expenses(c, projectId),
    queryFn: () => api(`/api/v1/projects/${projectId}/expenses`, z.array(Expense)),
    enabled,
  });
}

export interface ExpenseInput {
  category: ExpenseCategory;
  description: string;
  reference?: string;
  expense_date: string;
  amount: string;
}

export function useExpenseMutations(projectId: string) {
  const c = useCompanyId();
  const qc = useQueryClient();
  const settle = () => {
    void qc.invalidateQueries({ queryKey: qk.expenses(c, projectId) });
    void qc.invalidateQueries({ queryKey: qk.profitability(c) });
  };
  const create = useMutation({
    mutationFn: (b: ExpenseInput) => api(`/api/v1/projects/${projectId}/expenses`, Expense, { method: 'POST', body: b }),
    onSettled: settle,
  });
  const cancel = useMutation({
    mutationFn: (b: { id: string; row_version: number; reason: string }) =>
      api(`/api/v1/expenses/${b.id}/cancel`, Expense, { method: 'POST', body: { row_version: b.row_version, reason: b.reason } }),
    onSettled: settle,
  });
  return { create, cancel };
}

// ---------------------------------------------------------------------
// Facturación CFDI 4.0 y cobranza
// ---------------------------------------------------------------------
export function useInvoicingCatalogs() {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.invoicingCatalogs(c),
    queryFn: () => api('/api/v1/invoicing/catalogs', InvoicingCatalogs),
    staleTime: Infinity,
  });
}

export function useInvoices() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.invoices(c), queryFn: () => api('/api/v1/invoices', z.array(InvoiceSummary)) });
}

export function useInvoice(id: string) {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.invoice(c, id), queryFn: () => api(`/api/v1/invoices/${id}`, InvoiceDetail) });
}

export function useInvoiceable(order: string) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.invoiceable(c, order),
    queryFn: () => api(`/api/v1/sales/orders/${order}/invoices`, Invoiceable),
  });
}

export function useOpenInvoices() {
  const c = useCompanyId();
  return useQuery({
    queryKey: [...qk.invoices(c), 'open'],
    queryFn: () => api('/api/v1/invoices?open=true', z.array(InvoiceSummary)),
  });
}

export interface NewInvoiceBody {
  serie?: string;
  uso_cfdi: string;
  metodo_pago: 'PUE' | 'PPD';
  forma_pago: string;
  condiciones_pago?: string;
  receptor_nombre?: string;
  replaces_invoice_id?: string;
  lines: {
    sales_order_line_id: string;
    quantity: string;
    clave_prod_serv?: string;
    clave_unidad: string;
    iva_retention_rate?: string;
  }[];
}

/** Todo lo que cambia con una factura o un cobro (incluida la rentabilidad). */
function useBillingRefresh() {
  const c = useCompanyId();
  const qc = useQueryClient();
  return () => {
    void qc.invalidateQueries({ queryKey: qk.invoices(c) });
    void qc.invalidateQueries({ queryKey: qk.payments(c) });
    void qc.invalidateQueries({ queryKey: qk.profitability(c) });
    void qc.invalidateQueries({ queryKey: qk.orders(c) });
  };
}

function useInvoiceAction(path: 'stamp' | 'discard', refresh: () => void) {
  return useMutation({
    mutationFn: (v: { id: string; row_version: number }) =>
      api(`/api/v1/invoices/${v.id}/${path}`, InvoiceDetail, { method: 'POST', body: { row_version: v.row_version } }),
    onSettled: refresh,
  });
}

export function useInvoiceMutations() {
  const refresh = useBillingRefresh();
  const create = useMutation({
    mutationFn: (v: { order: string; body: NewInvoiceBody }) =>
      api(`/api/v1/sales/orders/${v.order}/invoices`, InvoiceDetail, { method: 'POST', body: v.body }),
    onSettled: refresh,
  });
  const stamp = useInvoiceAction('stamp', refresh);
  const discard = useInvoiceAction('discard', refresh);
  const cancel = useMutation({
    mutationFn: (v: { id: string; row_version: number; motivo: string; replacement_invoice_id?: string }) => {
      const { id, ...body } = v;
      return api(`/api/v1/invoices/${id}/cancel`, InvoiceDetail, { method: 'POST', body });
    },
    onSettled: refresh,
  });
  return { create, stamp, discard, cancel };
}

export function usePayments() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.payments(c), queryFn: () => api('/api/v1/payments', PaymentList) });
}

export function usePaymentMutations() {
  const refresh = useBillingRefresh();
  const create = useMutation({
    mutationFn: (b: {
      customer_id: string;
      paid_at: string;
      forma_pago: string;
      amount: string;
      reference?: string;
      allocations: { invoice_id: string; amount: string }[];
    }) => api('/api/v1/payments', Payment, { method: 'POST', body: b }),
    onSettled: refresh,
  });
  const rep = useMutation({
    mutationFn: (v: { id: string; row_version: number }) =>
      api(`/api/v1/payments/${v.id}/rep`, Payment, { method: 'POST', body: { row_version: v.row_version } }),
    onSettled: refresh,
  });
  const cancel = useMutation({
    mutationFn: (v: { id: string; row_version: number; reason: string }) =>
      api(`/api/v1/payments/${v.id}/cancel`, Payment, {
        method: 'POST',
        body: { row_version: v.row_version, reason: v.reason },
      }),
    onSettled: refresh,
  });
  return { create, rep, cancel };
}

// ---- Usuarios de la razón social activa (solo admin) ----

export function useMe(enabled: boolean) {
  return useQuery({ queryKey: ['me', 'profile'], queryFn: () => api('/api/v1/me', Profile, { company: false }), enabled });
}

export function useMembers(enabled: boolean) {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.members(c), queryFn: () => api('/api/v1/admin/users', z.array(Member)), enabled });
}

export interface NewUserInput {
  email: string;
  display_name: string;
  role: Role;
  permissions: Permission[];
}

export function useMemberMutations() {
  const c = useCompanyId();
  const qc = useQueryClient();
  const refresh = () => qc.invalidateQueries({ queryKey: qk.members(c) });
  const create = useMutation({
    mutationFn: (body: NewUserInput) => api('/api/v1/admin/users', CreatedUser, { method: 'POST', body }),
    onSettled: refresh,
  });
  const revoke = useMutation({
    mutationFn: ({ user, role }: { user: string; role: Role }) =>
      api(`/api/v1/admin/users/${user}/roles/${role}/revoke`, z.null(), { method: 'POST' }),
    onSettled: refresh,
  });
  return { create, revoke };
}

// ---- Documentos y asistente ----

export function useAssistantStatus() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.assistantStatus(c), queryFn: () => api('/api/v1/assistant/status', AssistantStatus) });
}

export function useDocuments() {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.documents(c),
    queryFn: () => api('/api/v1/documents', z.array(DocumentRow)),
    // Mientras haya documentos en indexación, se refresca cada 2 s.
    refetchInterval: (q) =>
      q.state.data?.some((d) => d.status === 'pending' || d.status === 'indexing') ? 2000 : false,
  });
}

export type UploadInput = {
  title: string;
  file_name: string;
  content_base64: string;
  project_id: string | null;
  allowed_roles: string[];
};

export function useDocumentMutations() {
  const c = useCompanyId();
  const qc = useQueryClient();
  const refresh = () => qc.invalidateQueries({ queryKey: qk.documents(c) });
  const upload = useMutation({
    mutationFn: (b: UploadInput) => api('/api/v1/documents', UploadedDocument, { method: 'POST', body: b }),
    onSettled: refresh,
  });
  const archive = useMutation({
    mutationFn: (d: { id: string; row_version: number }) =>
      api(`/api/v1/documents/${d.id}/archive`, DocumentRow, { method: 'POST', body: { row_version: d.row_version } }),
    onSettled: refresh,
  });
  const reindex = useMutation({
    mutationFn: (id: string) => api(`/api/v1/documents/${id}/reindex`, z.object({ queued: z.boolean() }), { method: 'POST' }),
    onSettled: refresh,
  });
  return { upload, archive, reindex };
}

export function useAsk() {
  return useMutation({
    mutationFn: (b: { question: string; project_id: string | null }) =>
      api('/api/v1/assistant/ask', AskResponse, { method: 'POST', body: b }),
  });
}

export function useProjectMembers(projectId: string | null) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.projectMembers(c, projectId ?? ''),
    enabled: !!projectId,
    queryFn: () => api(`/api/v1/projects/${projectId}/members`, z.array(ProjectMember)),
  });
}

export function useProjectMemberMutations(projectId: string) {
  const c = useCompanyId();
  const qc = useQueryClient();
  const refresh = () => qc.invalidateQueries({ queryKey: qk.projectMembers(c, projectId) });
  const add = useMutation({
    mutationFn: (user_id: string) =>
      api(`/api/v1/projects/${projectId}/members`, z.null(), { method: 'POST', body: { user_id } }),
    onSettled: refresh,
  });
  const remove = useMutation({
    mutationFn: (user_id: string) =>
      api(`/api/v1/projects/${projectId}/members/${user_id}`, z.null(), { method: 'DELETE' }),
    onSettled: refresh,
  });
  return { add, remove };
}

// ---- Mensajería ----

export function usePeople() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.people(c), queryFn: () => api('/api/v1/messaging/people', z.array(Person)) });
}

export function useConversations() {
  const c = useCompanyId();
  return useQuery({ queryKey: qk.conversations(c), queryFn: () => api('/api/v1/conversations', z.array(Conversation)) });
}

export function useConversationMessages(id: string | null) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.conversationMessages(c, id ?? ''),
    enabled: !!id,
    queryFn: () => api(`/api/v1/conversations/${id}/messages`, z.array(ChatMessage)),
  });
}

export function useConversationMembers(id: string | null) {
  const c = useCompanyId();
  return useQuery({
    queryKey: qk.conversationMembers(c, id ?? ''),
    enabled: !!id,
    queryFn: () => api(`/api/v1/conversations/${id}/members`, z.array(Person)),
  });
}

export type OpenConversation =
  | { kind: 'group'; title: string; members: string[] }
  | { kind: 'direct'; user_id: string }
  | { kind: 'project'; project_id: string };

export function useMessagingMutations() {
  const c = useCompanyId();
  const qc = useQueryClient();
  const refreshList = () => qc.invalidateQueries({ queryKey: qk.conversations(c) });
  const open = useMutation({
    mutationFn: (b: OpenConversation) => api('/api/v1/conversations', Conversation, { method: 'POST', body: b }),
    onSettled: refreshList,
  });
  const send = useMutation({
    mutationFn: (b: { conversation: string; body: string; client_id: string }) =>
      api(`/api/v1/conversations/${b.conversation}/messages`, ChatMessage, {
        method: 'POST',
        body: { body: b.body, client_id: b.client_id },
      }),
    onSettled: (_d, _e, v) => {
      void qc.invalidateQueries({ queryKey: qk.conversationMessages(c, v.conversation) });
      void refreshList();
    },
  });
  const retract = useMutation({
    mutationFn: (m: { id: string; conversation: string }) =>
      api(`/api/v1/messages/${m.id}/retract`, ChatMessage, { method: 'POST' }),
    onSettled: (_d, _e, v) => qc.invalidateQueries({ queryKey: qk.conversationMessages(c, v.conversation) }),
  });
  const read = useMutation({
    mutationFn: (id: string) => api(`/api/v1/conversations/${id}/read`, z.null(), { method: 'POST' }),
    onSettled: refreshList,
  });
  const addMembers = useMutation({
    mutationFn: (b: { conversation: string; user_ids: string[] }) =>
      api(`/api/v1/conversations/${b.conversation}/members`, z.array(Person), {
        method: 'POST',
        body: { user_ids: b.user_ids },
      }),
    onSettled: (_d, _e, v) => qc.invalidateQueries({ queryKey: qk.conversationMembers(c, v.conversation) }),
  });
  const leave = useMutation({
    mutationFn: (b: { conversation: string; user: string }) =>
      api(`/api/v1/conversations/${b.conversation}/members/${b.user}`, z.null(), { method: 'DELETE' }),
    onSettled: refreshList,
  });
  return { open, send, retract, read, addMembers, leave };
}
