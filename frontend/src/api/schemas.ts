import { z } from 'zod';

// Decimales siempre como cadena; null se permite donde el servidor oculta costos.
export const Decimal = z.string().regex(/^-?\d+(\.\d+)?$/, 'decimal inválido');
export const Uuid = z.string().uuid();

export const Role = z.enum(['operations', 'hr', 'sales', 'billing', 'purchasing', 'payments', 'admin']);
export type Role = z.infer<typeof Role>;
export const Permission = z.enum([
  'CAN_VIEW_PROFITABILITY',
  'CAN_VIEW_GROUP_CONSOLIDATION',
  'CAN_MANAGE_CSD',
  'CAN_AUTHORIZE_PAYMENTS',
]);
export type Permission = z.infer<typeof Permission>;

export const CompanyBadge = z.object({
  id: Uuid,
  legal_name: z.string(),
  rfc: z.string(),
  badge_color: z.string().regex(/^#[0-9A-Fa-f]{6}$/),
});
export type CompanyBadge = z.infer<typeof CompanyBadge>;

export const ActiveContext = z.object({
  company_id: Uuid,
  user_id: Uuid,
  roles: z.array(Role),
  permissions: z.array(Permission),
});
export type ActiveContext = z.infer<typeof ActiveContext>;

export const Stage = z.enum(['mh', 'wm_activas', 'terminadas_mh', 'terminadas_walmart', 'cancelados']);
export type Stage = z.infer<typeof Stage>;

export const ProjectRow = z.object({
  id: Uuid,
  name: z.string(),
  stage: Stage,
  status: z.string(),
  external_obra_id: z.string().nullable(),
  sales_order_folio: z.string().nullable(),
  sales_order_id: Uuid.nullable(),
  currency_id: z.enum(['MXN', 'USD']),
  contract_amount: Decimal,
  budget_total: Decimal.nullable(),
  row_version: z.number().int(),
});
export type ProjectRow = z.infer<typeof ProjectRow>;

export const BudgetLine = z.object({
  id: Uuid,
  sequence: z.number().int(),
  product_id: Uuid.nullable(),
  description: z.string(),
  unit: z.string(),
  quantity: Decimal,
  unit_cost: Decimal.nullable(),
  subtotal: Decimal.nullable(),
  row_version: z.number().int(),
});
export type BudgetLine = z.infer<typeof BudgetLine>;

export const Explosion = z.object({
  project_id: Uuid,
  costs_visible: z.boolean(),
  lines: z.array(BudgetLine),
  presupuestado: Decimal.nullable(),
});
export type Explosion = z.infer<typeof Explosion>;

export const Party = z.object({
  id: Uuid,
  legal_name: z.string(),
  rfc: z.string().nullable(),
  is_customer: z.boolean(),
  is_supplier: z.boolean(),
});
export type Party = z.infer<typeof Party>;

export const OrderStatus = z.enum(['quotation', 'quotation_sent', 'sale_order', 'cancelled']);
export type OrderStatus = z.infer<typeof OrderStatus>;

export const OrderSummary = z.object({
  id: Uuid,
  folio: z.string(),
  status: OrderStatus,
  customer_id: Uuid,
  customer_name: z.string(),
  nombre_proyecto_obra: z.string(),
  folio_oc_cliente: z.string().nullable(),
  currency_id: z.enum(['MXN', 'USD']),
  amount_untaxed: Decimal,
  amount_tax: Decimal,
  amount_total: Decimal,
  row_version: z.number().int(),
  created_at: z.string(),
});
export type OrderSummary = z.infer<typeof OrderSummary>;

export const OrderLine = z.object({
  id: Uuid,
  sequence: z.number().int(),
  product_id: Uuid.nullable(),
  description: z.string(),
  unit: z.string(),
  quantity: Decimal,
  unit_price: Decimal,
  tax_rate: Decimal,
  subtotal: Decimal,
  row_version: z.number().int(),
});

export const Order = OrderSummary.extend({
  terms_doc: z.unknown().nullable(),
  lines: z.array(OrderLine),
});
export type Order = z.infer<typeof Order>;

export const IdResponse = z.object({ id: Uuid });
export const VersionResponse = z.object({ row_version: z.number().int() });
export const ApiErrorBody = z.object({ error: z.string(), detalle: z.string().nullable().optional() });

// ---- Compras ----
export const PoStatus = z.enum(['draft', 'approved', 'partially_received', 'received', 'cancelled']);
export type PoStatus = z.infer<typeof PoStatus>;

export const PoSummary = z.object({
  id: Uuid,
  folio: z.string(),
  status: PoStatus,
  supplier_id: Uuid,
  supplier_name: z.string(),
  project_id: Uuid.nullable(),
  project_name: z.string().nullable(),
  currency_id: z.enum(['MXN', 'USD']),
  amount_untaxed: Decimal,
  created_by: Uuid.nullable(),
  approved_by: Uuid.nullable(),
  row_version: z.number().int(),
  created_at: z.string(),
});
export type PoSummary = z.infer<typeof PoSummary>;

export const PoLine = z.object({
  id: Uuid,
  sequence: z.number().int(),
  budget_line_id: Uuid.nullable(),
  description: z.string(),
  unit: z.string(),
  quantity: Decimal,
  quantity_received: Decimal,
  unit_cost: Decimal,
  subtotal: Decimal,
});
export type PoLine = z.infer<typeof PoLine>;

export const SupplierInvoice = z.object({
  id: Uuid,
  sat_uuid: Uuid,
  issuer_rfc: z.string(),
  subtotal: Decimal,
  total: Decimal,
  match_status: z.enum(['matched', 'mismatch']),
  match_detail: z.object({ problemas: z.array(z.string()).optional() }).passthrough(),
  sat_status: z.string(),
});
export type SupplierInvoice = z.infer<typeof SupplierInvoice>;

export const PurchaseOrder = PoSummary.extend({
  lines: z.array(PoLine),
  invoices: z.array(SupplierInvoice),
});
export type PurchaseOrder = z.infer<typeof PurchaseOrder>;

export const ExecutionLine = z.object({
  budget_line_id: Uuid,
  sequence: z.number().int(),
  description: z.string(),
  unit: z.string(),
  budget_qty: Decimal,
  committed_qty: Decimal,
  received_qty: Decimal,
  issued_qty: Decimal,
  returned_qty: Decimal,
  pending_qty: Decimal,
  budget_amt: Decimal.nullable(),
  committed_amt: Decimal.nullable(),
  received_amt: Decimal.nullable(),
  issued_amt: Decimal.nullable(),
  returned_amt: Decimal.nullable(),
  pending_amt: Decimal.nullable(),
  over_cost: z.boolean(),
  over_quantity: z.boolean(),
});
export type ExecutionLine = z.infer<typeof ExecutionLine>;

export const Execution = z.object({
  project_id: Uuid,
  costs_visible: z.boolean(),
  lines: z.array(ExecutionLine),
  unbudgeted: z.array(
    z.object({
      source: z.string(),
      ref_folio: z.string().nullable(),
      description: z.string(),
      unit: z.string(),
      quantity: Decimal,
      amount: Decimal.nullable(),
    }),
  ),
  totals: z
    .object({
      presupuestado: Decimal,
      comprometido: Decimal,
      recibido: Decimal,
      salidas: Decimal,
      devoluciones: Decimal,
      fuera_de_presupuesto: Decimal,
      pendiente: Decimal,
    })
    .nullable(),
});
export type Execution = z.infer<typeof Execution>;

// ---- Conectores ----
export const SourceSystem = z.enum(['contrataciones-mh', 'checador', 'mh_soluciones', 'capacitaciones-mh']);
export type SourceSystem = z.infer<typeof SourceSystem>;

export const ConnectorKey = z.object({
  id: Uuid,
  key_id: z.string(),
  source_system: SourceSystem,
  created_at: z.string(),
  revoked_at: z.string().nullable(),
  last_used_at: z.string().nullable(),
});
export type ConnectorKey = z.infer<typeof ConnectorKey>;

export const IssuedKey = ConnectorKey.extend({ secret: z.string().startsWith('whsec_') });
export type IssuedKey = z.infer<typeof IssuedKey>;

export const InboxEvent = z.object({
  id: Uuid,
  source_system: SourceSystem,
  event_id: z.string(),
  event_type: z.string(),
  received_at: z.string(),
  status: z.enum(['pending', 'processed', 'failed', 'ignored']),
  attempts: z.number().int(),
  last_error: z.string().nullable(),
  result_ref: Uuid.nullable(),
});
export type InboxEvent = z.infer<typeof InboxEvent>;

export const Receipt = z.object({ inbox_id: Uuid, status: z.string(), error: z.string().optional() });

export const OutboxEvent = z.object({
  id: Uuid,
  topic: z.string(),
  aggregate_id: Uuid,
  payload: z.record(z.string(), z.unknown()),
  created_at: z.string(),
  status: z.enum(['pending', 'delivered', 'dead']),
  attempts: z.number().int(),
});
export type OutboxEvent = z.infer<typeof OutboxEvent>;

// ---- Rentabilidad ----
export const ProjectProfitability = z.object({
  project_id: Uuid,
  name: z.string(),
  stage: Stage,
  status: z.string(),
  external_obra_id: z.string().nullable(),
  currency_id: z.enum(['MXN', 'USD']),
  fx_rate: Decimal,
  sales_order_folio: z.string().nullable(),
  contrato_mxn: Decimal,
  presupuesto: Decimal,
  compras: Decimal,
  almacen: Decimal,
  gastos: Decimal,
  costo_real: Decimal,
  comprometido: Decimal,
  costo_proyectado: Decimal,
  margen: Decimal,
  margen_pct: Decimal.nullable(),
  margen_proyectado: Decimal,
  margen_proyectado_pct: Decimal.nullable(),
  ejercido_pct: Decimal.nullable(),
  oc_otra_moneda: z.number().int(),
  facturado: Decimal,
  cobrado: Decimal,
  por_cobrar: Decimal,
  por_facturar: Decimal,
  flujo: Decimal,
  alertas: z.array(z.string()),
});
export type ProjectProfitability = z.infer<typeof ProjectProfitability>;

export const Profitability = z.object({
  summary: z.object({
    obras: z.number().int(),
    contrato_mxn: Decimal,
    costo_real: Decimal,
    comprometido: Decimal,
    margen: Decimal,
    margen_pct: Decimal.nullable(),
    obras_con_margen_negativo: z.number().int(),
    facturado: Decimal,
    cobrado: Decimal,
    por_cobrar: Decimal,
  }),
  projects: z.array(ProjectProfitability),
});
export type Profitability = z.infer<typeof Profitability>;

export const ProfitabilityDetail = ProjectProfitability.extend({
  por_categoria: z.array(z.object({ bucket: z.string(), monto: Decimal })),
  por_mes: z.array(z.object({ mes: z.string(), compras: Decimal, almacen: Decimal, gastos: Decimal, acumulado: Decimal })),
});
export type ProfitabilityDetail = z.infer<typeof ProfitabilityDetail>;

export const ExpenseCategory = z.enum(['mano_de_obra', 'subcontrato', 'renta_equipo', 'fletes', 'viaticos', 'otros']);
export type ExpenseCategory = z.infer<typeof ExpenseCategory>;

export const Expense = z.object({
  id: Uuid,
  project_id: Uuid,
  category: ExpenseCategory,
  description: z.string(),
  supplier_id: Uuid.nullable(),
  supplier_name: z.string().nullable(),
  reference: z.string().nullable(),
  expense_date: z.string(),
  amount: Decimal,
  created_at: z.string(),
  cancelled_at: z.string().nullable(),
  cancel_reason: z.string().nullable(),
  row_version: z.number().int(),
});
export type Expense = z.infer<typeof Expense>;

// ---------------------------------------------------------------------
// Facturación CFDI 4.0 y cobranza
// ---------------------------------------------------------------------
const Entry = z.object({ code: z.string(), label: z.string() });
export const InvoicingCatalogs = z.object({
  regimenes: z.array(Entry.extend({ moral: z.boolean(), fisica: z.boolean() })),
  usos: z.array(Entry.extend({ regimenes: z.array(z.string()) })),
  formas_pago: z.array(Entry),
  metodos_pago: z.array(Entry),
  motivos_cancelacion: z.array(Entry),
  objeto_imp: z.array(Entry),
  retenciones_iva: z.array(Entry),
  pendiente: z.string(),
  pac_mode: z.enum(['simulado', 'pac']).nullable(),
});
export type InvoicingCatalogs = z.infer<typeof InvoicingCatalogs>;

export const InvoiceStatus = z.enum(['draft', 'stamped', 'cancel_pending', 'cancelled', 'discarded']);
export type InvoiceStatus = z.infer<typeof InvoiceStatus>;

export const InvoiceSummary = z.object({
  id: Uuid,
  serie: z.string(),
  folio: z.number().int().nullable(),
  status: InvoiceStatus,
  sales_order_id: Uuid,
  sales_order_folio: z.string(),
  project_id: Uuid.nullable(),
  project_name: z.string().nullable(),
  customer_id: Uuid,
  receptor_nombre: z.string(),
  receptor_rfc: z.string(),
  metodo_pago: z.enum(['PUE', 'PPD']),
  forma_pago: z.string(),
  currency_id: z.enum(['MXN', 'USD']),
  subtotal: Decimal,
  total: Decimal,
  pagado: Decimal,
  saldo: Decimal,
  issued_at: z.string().nullable(),
  cfdi_uuid: Uuid.nullable(),
  stamp_mode: z.enum(['simulado', 'pac']).nullable(),
  created_at: z.string(),
  row_version: z.number().int(),
});
export type InvoiceSummary = z.infer<typeof InvoiceSummary>;

const Related = z.object({
  id: Uuid,
  serie: z.string(),
  folio: z.number().int().nullable(),
  status: InvoiceStatus,
  cfdi_uuid: Uuid.nullable(),
});

export const InvoiceDetail = InvoiceSummary.extend({
  receptor_regimen: z.string(),
  receptor_cp: z.string(),
  uso_cfdi: z.string(),
  condiciones_pago: z.string().nullable(),
  tipo_cambio: Decimal,
  iva_trasladado: Decimal,
  iva_retenido: Decimal,
  cancel_motivo: z.string().nullable(),
  cancel_replacement_uuid: Uuid.nullable(),
  cancel_requested_at: z.string().nullable(),
  cancelled_at: z.string().nullable(),
  stamped_at: z.string().nullable(),
  lines: z.array(
    z.object({
      id: Uuid,
      sales_order_line_id: Uuid,
      sequence: z.number().int(),
      clave_prod_serv: z.string(),
      clave_unidad: z.string(),
      no_identificacion: z.string().nullable(),
      description: z.string(),
      unit: z.string(),
      quantity: Decimal,
      unit_price: Decimal,
      objeto_imp: z.string(),
      tax_rate: Decimal,
      iva_retention_rate: Decimal,
      importe: Decimal,
      iva: Decimal,
      iva_retenido: Decimal,
    }),
  ),
  payments: z.array(
    z.object({
      payment_id: Uuid,
      paid_at: z.string(),
      forma_pago: z.string(),
      amount: Decimal,
      num_parcialidad: z.number().int(),
      saldo_insoluto: Decimal,
      status: z.enum(['active', 'cancelled']),
      rep_uuid: Uuid.nullable(),
    }),
  ),
  replaces: Related.nullable(),
  replaced_by: z.array(Related),
});
export type InvoiceDetail = z.infer<typeof InvoiceDetail>;

export const Invoiceable = z.object({
  sales_order_id: Uuid,
  folio: z.string(),
  status: z.string(),
  currency_id: z.enum(['MXN', 'USD']),
  customer: z.object({
    id: Uuid,
    legal_name: z.string(),
    rfc: z.string().nullable(),
    tax_regime: z.string().nullable(),
    postal_code: z.string().nullable(),
  }),
  faltantes: z.array(z.string()),
  lines: z.array(
    z.object({
      id: Uuid,
      sequence: z.number().int(),
      description: z.string(),
      unit: z.string(),
      quantity: Decimal,
      unit_price: Decimal,
      tax_rate: Decimal,
      facturado: Decimal,
      disponible: Decimal,
      clave_prod_serv: z.string().nullable(),
    }),
  ),
  invoices: z.array(InvoiceSummary),
});
export type Invoiceable = z.infer<typeof Invoiceable>;

export const RepStatus = z.enum(['no_aplica', 'pendiente', 'vencido', 'timbrado', 'cancelado']);
export type RepStatus = z.infer<typeof RepStatus>;

export const Payment = z.object({
  id: Uuid,
  customer_id: Uuid,
  customer_name: z.string(),
  paid_at: z.string(),
  forma_pago: z.string(),
  amount: Decimal,
  reference: z.string().nullable(),
  status: z.enum(['active', 'cancelled']),
  rep_required: z.boolean(),
  rep_due_on: z.string(),
  rep_status: RepStatus,
  rep_serie: z.string(),
  rep_folio: z.number().int().nullable(),
  rep_uuid: Uuid.nullable(),
  rep_stamp_mode: z.enum(['simulado', 'pac']).nullable(),
  cancel_reason: z.string().nullable(),
  created_at: z.string(),
  row_version: z.number().int(),
  allocations: z.array(
    z.object({
      invoice_id: Uuid,
      serie: z.string(),
      folio: z.number().int().nullable(),
      metodo_pago: z.enum(['PUE', 'PPD']),
      cfdi_uuid: Uuid.nullable(),
      amount: Decimal,
      num_parcialidad: z.number().int(),
      saldo_anterior: Decimal,
      saldo_insoluto: Decimal,
    }),
  ),
});
export type Payment = z.infer<typeof Payment>;

export const PaymentList = z.object({
  resumen: z.object({
    por_cobrar: Decimal,
    facturas_abiertas: z.number().int(),
    reps_pendientes: z.number().int(),
    reps_vencidos: z.number().int(),
  }),
  payments: z.array(Payment),
});
export type PaymentList = z.infer<typeof PaymentList>;

// ---- Inicio de sesión y usuarios ----

export const LoginStage = z.enum(['change_password', 'enroll', 'mfa']);
export type LoginStage = z.infer<typeof LoginStage>;
export const LoginStep = z.object({ challenge: z.string().min(32), next: LoginStage });
export const EnrollInfo = z.object({ secret: z.string().regex(/^[A-Z2-7]+$/), otpauth_uri: z.string().startsWith('otpauth://totp/') });
export const SessionIssued = z.object({
  token: z.string().min(32),
  expires_at: z.string(),
  recovery_codes: z.array(z.string()).optional(),
});
export const Profile = z.object({
  user_id: z.string().uuid(),
  email: z.string(),
  display_name: z.string(),
  mfa_enrolled: z.boolean(),
  recovery_codes_left: z.number().int(),
});
export const Member = z.object({
  user_id: z.string().uuid(),
  email: z.string(),
  display_name: z.string(),
  active: z.boolean(),
  mfa_enrolled: z.boolean(),
  must_change_password: z.boolean(),
  locked: z.boolean(),
  roles: z.array(Role).nullable(),
  permissions: z.array(Permission).nullable(),
});
export type Member = z.infer<typeof Member>;
export const CreatedUser = z.object({
  user_id: z.string().uuid(),
  created: z.boolean(),
  temporary_password: z.string().optional(),
});
export type CreatedUser = z.infer<typeof CreatedUser>;

// ---- Documentos y asistente IA ----
export const DocStatus = z.enum(['pending', 'indexing', 'indexed', 'failed', 'archived']);
export const DocumentRow = z.object({
  id: Uuid,
  title: z.string(),
  file_name: z.string(),
  mime: z.string(),
  size_bytes: z.number().int(),
  project_id: Uuid.nullable(),
  project_name: z.string().nullable(),
  allowed_roles: z.array(Role),
  status: DocStatus,
  status_detail: z.string().nullable(),
  chunk_count: z.number().int(),
  embedding_model: z.string().nullable(),
  created_by: Uuid.nullable(),
  created_at: z.string(),
  indexed_at: z.string().nullable(),
  row_version: z.number().int(),
});
export type DocumentRow = z.infer<typeof DocumentRow>;
export const UploadedDocument = DocumentRow.extend({ queued: z.boolean() });
export const Citation = z.object({
  label: z.string(),
  chunk_id: Uuid,
  document_id: Uuid,
  title: z.string(),
  ordinal: z.number().int(),
  excerpt: z.string(),
});
export type Citation = z.infer<typeof Citation>;
export const AskResponse = z.object({
  id: Uuid,
  answer: z.string(),
  citations: z.array(Citation),
  no_information: z.boolean(),
  provider: z.string(),
  model: z.string().nullable(),
  simulation: z.object({ answer: z.boolean(), embeddings: z.boolean() }),
  from_cache: z.boolean(),
  flags: z.array(z.string()),
  retrieved: z.number().int(),
});
export type AskResponse = z.infer<typeof AskResponse>;
export const AssistantStatus = z.object({
  provider: z.string(),
  model: z.string().nullable(),
  embedding_model: z.string(),
  simulation: z.object({ answer: z.boolean(), embeddings: z.boolean() }),
  cache: z.boolean(),
  indexing: z.enum(['celery', 'en_linea', 'sin_worker']),
});
export type AssistantStatus = z.infer<typeof AssistantStatus>;
export const ProjectMember = z.object({
  user_id: Uuid,
  display_name: z.string(),
  email: z.string(),
  added_at: z.string(),
});
export type ProjectMember = z.infer<typeof ProjectMember>;
