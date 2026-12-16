import { create } from 'zustand';

// Token opaco en sessionStorage (se borra al cerrar la pestaña). En producción
// lo emitirá el flujo de inicio de sesión de identity-api; hoy es manual.
const KEY = 'mh.session.token';

interface SessionState {
  token: string | null;
  setToken: (t: string | null) => void;
}

export const useSession = create<SessionState>((set) => ({
  token: sessionStorage.getItem(KEY),
  setToken: (token) => {
    if (token) sessionStorage.setItem(KEY, token);
    else sessionStorage.removeItem(KEY);
    set({ token });
  },
}));
