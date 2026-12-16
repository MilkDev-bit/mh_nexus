import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { z } from 'zod';
import { useCompany } from '../stores/company';
import { api } from './client';
import { PayrollAllocation, PayrollImport, PayrollLine, PayrollReceipt, PayrollRun, RunAllocationSummary } from './schemas';

function useC(): string {
  const id = useCompany((s) => s.companyId);
  if (!id) throw new Error('Se requiere razón social activa');
  return id;
}

// Todas las claves cuelgan de la empresa: al cambiar de razón social se purgan.
const key = (c: string, ...rest: string[]) => ['company', c, 'payroll', ...rest];

export function usePayrollRuns() {
  const c = useC();
  return useQuery({ queryKey: key(c, 'runs'), queryFn: () => api('/api/v1/payroll/runs', z.array(PayrollRun)) });
}

export function usePayrollReceipts(run: string | null, enabled: boolean) {
  const c = useC();
  return useQuery({
    queryKey: key(c, 'receipts', run ?? ''),
    enabled: !!run && enabled,
    queryFn: () => api(`/api/v1/payroll/runs/${run}/receipts`, z.array(PayrollReceipt)),
  });
}

export function usePayrollLines(receipt: string | null) {
  const c = useC();
  return useQuery({
    queryKey: key(c, 'lines', receipt ?? ''),
    enabled: !!receipt,
    queryFn: () => api(`/api/v1/payroll/receipts/${receipt}/lines`, z.array(PayrollLine)),
  });
}

/** Totales por obra de una nómina (RH y Contabilidad). */
export function useRunAllocations(run: string) {
  const c = useC();
  return useQuery({
    queryKey: key(c, 'run-allocations', run),
    queryFn: () => api(`/api/v1/payroll/runs/${run}/allocations`, RunAllocationSummary),
  });
}

/** Reparto de un recibo (solo RH). */
export function useReceiptAllocations(receipt: string | null) {
  const c = useC();
  return useQuery({
    queryKey: key(c, 'allocations', receipt ?? ''),
    enabled: !!receipt,
    queryFn: () => api(`/api/v1/payroll/receipts/${receipt}/allocations`, z.array(PayrollAllocation)),
  });
}

export type EntryAccounts = {
  perceptions_account_id: string;
  other_payments_account_id: string | null;
  isr_account_id: string | null;
  imss_account_id: string | null;
  other_deductions_account_id: string | null;
  net_account_id: string;
};

export function usePayrollMutations() {
  const c = useC();
  const qc = useQueryClient();
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: key(c) });
    void qc.invalidateQueries({ queryKey: ['company', c, 'accounting'] });
    void qc.invalidateQueries({ queryKey: ['company', c, 'profitability'] });
  };
  return {
    importXml: useMutation({
      mutationFn: (xml: string) =>
        api('/api/v1/payroll/receipts/import', PayrollImport, {
          method: 'POST',
          raw: { body: xml, contentType: 'application/xml; charset=utf-8' },
        }),
      onSettled: refresh,
    }),
    cancel: useMutation({
      mutationFn: (b: { id: string; reason: string }) =>
        api(`/api/v1/payroll/receipts/${b.id}/cancel`, z.null(), { method: 'POST', body: { reason: b.reason } }),
      onSettled: refresh,
    }),
    control: useMutation({
      mutationFn: (b: { run: string; control_net: string | null }) =>
        api(`/api/v1/payroll/runs/${b.run}/control`, PayrollRun, {
          method: 'PATCH',
          body: { control_net: b.control_net },
        }),
      onSettled: refresh,
    }),
    allocateRun: useMutation({
      mutationFn: (b: { run: string; splits: { project_id: string; percent: string }[] }) =>
        api(`/api/v1/payroll/runs/${b.run}/allocations`, RunAllocationSummary, {
          method: 'POST',
          body: { splits: b.splits },
        }),
      onSettled: refresh,
    }),
    setAllocations: useMutation({
      mutationFn: (b: { receipt: string; splits: { project_id: string; amount: string }[] }) =>
        api(`/api/v1/payroll/receipts/${b.receipt}/allocations`, z.array(PayrollAllocation), {
          method: 'POST',
          body: { splits: b.splits },
        }),
      onSettled: refresh,
    }),
    entry: useMutation({
      mutationFn: (b: { run: string; accounts: EntryAccounts }) =>
        api(`/api/v1/payroll/runs/${b.run}/entry`, PayrollRun, { method: 'POST', body: b.accounts }),
      onSettled: refresh,
    }),
  };
}
