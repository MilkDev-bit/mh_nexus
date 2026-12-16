import { useQueryClient } from '@tanstack/react-query';
import { useNavigate } from 'react-router';
import { useCompany } from '../stores/company';
import { useOperational } from '../stores/operational';

/**
 * Cambio de razón social: purga TOTAL antes de renderizar la nueva empresa.
 *  1. queryClient.clear(): ningún dato en caché de la empresa anterior.
 *  2. Reinicio de stores operativos (borradores, selección).
 *  3. Navegación a la portada para no dejar abierto un id de otra empresa.
 *  4. (Mensajería, incremento futuro) cerrar y reabrir el WebSocket.
 */
export function useSwitchCompany() {
  const qc = useQueryClient();
  const navigate = useNavigate();
  return (id: string, color: string) => {
    if (useCompany.getState().companyId === id) return;
    qc.cancelQueries();
    qc.clear();
    useOperational.getState().reset();
    useCompany.getState().set(id, color);
    navigate('/obras', { replace: true });
  };
}
