import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { z } from 'zod';
import { useCompany } from '../stores/company';
import { api, qk } from './client';
import {
  Account,
  BankAccount,
  Candidate,
  Entry,
  EntrySummary,
  ImportResult,
  Period,
  StatementLine,
  TrialBalance,
} from './schemas';

function useC(): string {
  const id = useCompany((s) => s.companyId);
  if (!id) throw new Error('Se requiere razón social activa');
  return id;
}

const prefix = (c: string) => ['company', c, 'accounting'];

export function useAccounts() {
  const c = useC();
  return useQuery({ queryKey: qk.accounts(c), queryFn: () => api('/api/v1/accounting/accounts', z.array(Account)) });
}

export function useEntries(y: number, m: number) {
  const c = useC();
  return useQuery({
    queryKey: qk.entries(c, y, m),
    queryFn: () => api(`/api/v1/accounting/entries?year=${y}&month=${m}`, z.array(EntrySummary)),
  });
}

export function useEntry(id: string | null) {
  const c = useC();
  return useQuery({
    queryKey: qk.entry(c, id ?? ''),
    enabled: !!id,
    queryFn: () => api(`/api/v1/accounting/entries/${id}`, Entry),
  });
}

export function useTrialBalance(y: number, m: number) {
  const c = useC();
  return useQuery({
    queryKey: qk.trialBalance(c, y, m),
    queryFn: () => api(`/api/v1/accounting/trial-balance?year=${y}&month=${m}`, TrialBalance),
  });
}

export function usePeriods() {
  const c = useC();
  return useQuery({ queryKey: qk.periods(c), queryFn: () => api('/api/v1/accounting/periods', z.array(Period)) });
}

export function useBankAccounts() {
  const c = useC();
  return useQuery({ queryKey: qk.bankAccounts(c), queryFn: () => api('/api/v1/banks/accounts', z.array(BankAccount)) });
}

export function useBankLines(bank: string | null, status: string) {
  const c = useC();
  return useQuery({
    queryKey: qk.bankLines(c, bank ?? '', status),
    enabled: !!bank,
    queryFn: () =>
      api(`/api/v1/banks/accounts/${bank}/lines${status ? `?status=${status}` : ''}`, z.array(StatementLine)),
  });
}

export function useCandidates(line: string | null) {
  const c = useC();
  return useQuery({
    queryKey: qk.candidates(c, line ?? ''),
    enabled: !!line,
    queryFn: () => api(`/api/v1/banks/lines/${line}/candidates`, z.array(Candidate)),
  });
}

export type LineDraft = { account_id: string; debit: string; credit: string; description?: string };
export type EntryDraft = { kind: 'ingreso' | 'egreso' | 'diario'; entry_date: string; concept: string; lines: LineDraft[] };

export function useAccountingMutations() {
  const c = useC();
  const qc = useQueryClient();
  const refresh = () => qc.invalidateQueries({ queryKey: prefix(c) });
  const m = <A,>(fn: (a: A) => Promise<unknown>) => useMutation({ mutationFn: fn, onSettled: refresh });
  return {
    loadBase: m(() => api('/api/v1/accounting/accounts/base', z.object({ created: z.number() }), { method: 'POST' })),
    createAccount: m((b: { code: string; name: string; nature: 'D' | 'A'; sat_code: string | null; parent_code: string | null }) =>
      api('/api/v1/accounting/accounts', Account, { method: 'POST', body: b }),
    ),
    createEntry: m((b: EntryDraft) => api('/api/v1/accounting/entries', Entry, { method: 'POST', body: b })),
    postEntry: m((e: { id: string; row_version: number }) =>
      api(`/api/v1/accounting/entries/${e.id}/post`, Entry, { method: 'POST', body: { row_version: e.row_version } }),
    ),
    deleteEntry: m((e: { id: string; row_version: number }) =>
      api(`/api/v1/accounting/entries/${e.id}`, z.null(), { method: 'DELETE', body: { row_version: e.row_version } }),
    ),
    reverseEntry: m((e: { id: string; entry_date: string; reason: string }) =>
      api(`/api/v1/accounting/entries/${e.id}/reverse`, Entry, {
        method: 'POST',
        body: { entry_date: e.entry_date, reason: e.reason },
      }),
    ),
    closePeriod: m((p: { y: number; m: number }) =>
      api(`/api/v1/accounting/periods/${p.y}/${p.m}/close`, Period, { method: 'POST' }),
    ),
    reopenPeriod: m((p: { y: number; m: number }) =>
      api(`/api/v1/accounting/periods/${p.y}/${p.m}/reopen`, Period, { method: 'POST' }),
    ),
    createBank: m((b: { name: string; bank_name: string; account_last4: string; ledger_account_id: string }) =>
      api('/api/v1/banks/accounts', BankAccount, { method: 'POST', body: b }),
    ),
    importCsv: useMutation({
      mutationFn: (b: { bank: string; csv: string }) =>
        api(`/api/v1/banks/accounts/${b.bank}/import`, ImportResult, {
          method: 'POST',
          raw: { body: b.csv, contentType: 'text/csv; charset=utf-8' },
        }),
      onSettled: refresh,
    }),
    matchLine: m((b: { line: string; entry_id: string; line_no: number }) =>
      api(`/api/v1/banks/lines/${b.line}/match`, StatementLine, {
        method: 'POST',
        body: { entry_id: b.entry_id, line_no: b.line_no },
      }),
    ),
    ignoreLine: m((b: { line: string; reason: string }) =>
      api(`/api/v1/banks/lines/${b.line}/ignore`, StatementLine, { method: 'POST', body: { reason: b.reason } }),
    ),
    reopenLine: m((line: string) => api(`/api/v1/banks/lines/${line}/reopen`, StatementLine, { method: 'POST' })),
    entryFromLine: m((b: { line: string; counter_account_id: string; concept: string | null }) =>
      api(`/api/v1/banks/lines/${b.line}/entry`, StatementLine, {
        method: 'POST',
        body: { counter_account_id: b.counter_account_id, concept: b.concept },
      }),
    ),
  };
}
