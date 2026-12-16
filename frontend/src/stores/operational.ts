import { create } from 'zustand';

// Estado operativo ligado a la razón social activa: borradores y selección.
// Se reinicia COMPLETO al cambiar de empresa (ver useSwitchCompany).

type DraftKey = `${string}:${string}:${string}`; // companyId:userId:threadId

interface OperationalState {
  drafts: Record<DraftKey, string>;
  selectedProjectId: string | null;
  setDraft: (key: DraftKey, text: string) => void;
  selectProject: (id: string | null) => void;
  reset: () => void;
}

const initial = { drafts: {}, selectedProjectId: null };

export const useOperational = create<OperationalState>((set) => ({
  ...initial,
  setDraft: (key, text) => set((s) => ({ drafts: { ...s.drafts, [key]: text } })),
  selectProject: (selectedProjectId) => set({ selectedProjectId }),
  reset: () => set(initial),
}));
