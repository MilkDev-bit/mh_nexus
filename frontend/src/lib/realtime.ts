import { useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { create } from 'zustand';
import { qk, wsUrl } from '../api/client';
import { RealtimeEvent } from '../api/schemas';
import { useSession } from '../stores/session';

type Status = 'conectando' | 'en_vivo' | 'reconectando' | 'sin_acceso';

export const useRealtimeStatus = create<{ status: Status; set: (s: Status) => void }>((set) => ({
  status: 'conectando',
  set: (status) => set({ status }),
}));

/**
 * Conexión de avisos en tiempo real para la razón social activa. Se monta
 * dentro del árbol que se remonta al cambiar de empresa: al cambiar, el
 * socket anterior se cierra y se abre otro autenticado para la nueva.
 * Los avisos no traen texto: solo se invalidan consultas y se vuelve a pedir
 * el contenido por HTTP.
 */
export function useRealtime(companyId: string) {
  const qc = useQueryClient();
  const token = useSession((s) => s.token);
  const setStatus = useRealtimeStatus((s) => s.set);

  useEffect(() => {
    if (!token) return;
    let ws: WebSocket | null = null;
    let stopped = false;
    let attempt = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const connect = () => {
      setStatus(attempt === 0 ? 'conectando' : 'reconectando');
      ws = new WebSocket(wsUrl());
      ws.onopen = () => ws?.send(JSON.stringify({ type: 'auth', token, company_id: companyId }));
      ws.onmessage = (m) => {
        let raw: unknown;
        try {
          raw = JSON.parse(String(m.data));
        } catch {
          return;
        }
        const ev = RealtimeEvent.safeParse(raw);
        if (!ev.success) return;
        if (ev.data.type === 'ready') {
          attempt = 0;
          setStatus('en_vivo');
          // Lo que pasó mientras no había conexión.
          void qc.invalidateQueries({ queryKey: qk.conversations(companyId) });
          return;
        }
        if (ev.data.type === 'resync') {
          void qc.invalidateQueries({ queryKey: ['company', companyId, 'conversations'] });
          return;
        }
        void qc.invalidateQueries({ queryKey: qk.conversations(companyId) });
        void qc.invalidateQueries({ queryKey: qk.conversationMessages(companyId, ev.data.conversation_id) });
        if (ev.data.type === 'membership') {
          void qc.invalidateQueries({ queryKey: qk.conversationMembers(companyId, ev.data.conversation_id) });
        }
      };
      ws.onclose = (e) => {
        if (stopped) return;
        // 4401/4403: sesión o membresía inválida; no se insiste.
        if (e.code === 4401 || e.code === 4403) {
          setStatus('sin_acceso');
          return;
        }
        attempt += 1;
        setStatus('reconectando');
        const delay = Math.min(30_000, 1000 * 2 ** Math.min(attempt, 5)) * (0.5 + Math.random() / 2);
        timer = setTimeout(connect, delay);
      };
    };
    connect();
    return () => {
      stopped = true;
      if (timer) clearTimeout(timer);
      ws?.close(1000, 'cambio');
    };
  }, [companyId, token, qc, setStatus]);
}
