import { create } from 'zustand';

const KEY = 'mh.company.active';

interface CompanyState {
  /** Razón social activa. Nunca hay modo "todas las empresas". */
  companyId: string | null;
  badgeColor: string | null;
  set: (id: string | null, color: string | null) => void;
}

export const useCompany = create<CompanyState>((set) => ({
  companyId: sessionStorage.getItem(KEY),
  badgeColor: null,
  set: (companyId, badgeColor) => {
    if (companyId) sessionStorage.setItem(KEY, companyId);
    else sessionStorage.removeItem(KEY);
    set({ companyId, badgeColor });
  },
}));
