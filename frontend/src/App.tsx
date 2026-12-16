import { lazy, Suspense } from 'react';
import { Navigate, Outlet, Route, Routes } from 'react-router';
import { Login } from './components/Login';
import { TopBar } from './components/TopBar';
import { Connectors } from './pages/Connectors';
import { Users } from './pages/Users';
import { Explosion } from './pages/Explosion';
import { Kanban } from './pages/Kanban';
import { PurchaseDetail, PurchasesList } from './pages/Purchases';
import { NewQuotation, OrderDetail, SalesList } from './pages/Sales';
import { useCompany } from './stores/company';
import { useSession } from './stores/session';
import { useRealtime } from './lib/realtime';

// Rentabilidad carga ECharts: se baja solo cuando alguien entra ahí.
const profitability = () => import('./pages/Profitability');
const ProfitabilityList = lazy(() => profitability().then((m) => ({ default: m.ProfitabilityList })));
const ProfitabilityProject = lazy(() => profitability().then((m) => ({ default: m.ProfitabilityProject })));
const ProjectExpensesPage = lazy(() => profitability().then((m) => ({ default: m.ProjectExpensesPage })));
const invoicing = () => import('./pages/Invoicing');
const InvoicesList = lazy(() => invoicing().then((m) => ({ default: m.InvoicesList })));
const InvoiceDetail = lazy(() => invoicing().then((m) => ({ default: m.InvoiceDetail })));
const NewInvoicePage = lazy(() => invoicing().then((m) => ({ default: m.NewInvoicePage })));
const Assistant = lazy(() => import('./pages/Assistant').then((m) => ({ default: m.Assistant })));
const Messages = lazy(() => import('./pages/Messages').then((m) => ({ default: m.Messages })));
const Accounting = lazy(() => import('./pages/Accounting').then((m) => ({ default: m.Accounting })));
const Payroll = lazy(() => import('./pages/Payroll').then((m) => ({ default: m.Payroll })));
const OdooMigration = lazy(() => import('./pages/OdooMigration').then((m) => ({ default: m.OdooMigration })));
const Collections = lazy(() => import('./pages/Collections').then((m) => ({ default: m.Collections })));

/** Guard: sesión + razón social activa. Sin empresa no hay vistas operativas. */
function RequireCompany() {
  const companyId = useCompany((s) => s.companyId);
  if (!companyId) {
    return <main className="center"><p className="card">Elige una razón social en la barra superior para continuar.</p></main>;
  }
  // key: remonta todo el árbol operativo al cambiar de empresa (y reabre el
  // WebSocket de avisos autenticado para la nueva razón social).
  return (
    <main className="content" key={companyId}>
      <Realtime companyId={companyId} />
      <Suspense fallback={<p>Cargando…</p>}>
        <Outlet />
      </Suspense>
    </main>
  );
}

function Realtime({ companyId }: { companyId: string }) {
  useRealtime(companyId);
  return null;
}

export function App() {
  const token = useSession((s) => s.token);
  if (!token) return <Login />;
  return (
    <>
      <TopBar />
      <Routes>
        <Route element={<RequireCompany />}>
          <Route path="/obras" element={<Kanban />} />
          <Route path="/obras/:id" element={<Explosion />} />
          <Route path="/ventas" element={<SalesList />} />
          <Route path="/ventas/nueva" element={<NewQuotation />} />
          <Route path="/ventas/:id" element={<OrderDetail />} />
          <Route path="/compras" element={<PurchasesList />} />
          <Route path="/compras/:id" element={<PurchaseDetail />} />
          <Route path="/conectores" element={<Connectors />} />
          <Route path="/usuarios" element={<Users />} />
          <Route path="/rentabilidad" element={<ProfitabilityList />} />
          <Route path="/rentabilidad/:id" element={<ProfitabilityProject />} />
          <Route path="/obras/:id/gastos" element={<ProjectExpensesPage />} />
          <Route path="/facturas" element={<InvoicesList />} />
          <Route path="/facturas/:id" element={<InvoiceDetail />} />
          <Route path="/ventas/:id/facturar" element={<NewInvoicePage />} />
          <Route path="/cobranza" element={<Collections />} />
          <Route path="/asistente" element={<Assistant />} />
          <Route path="/mensajes" element={<Messages />} />
          <Route path="/contabilidad" element={<Accounting />} />
          <Route path="/nomina" element={<Payroll />} />
          <Route path="/migracion-odoo" element={<OdooMigration />} />
        </Route>
        <Route path="*" element={<Navigate to="/obras" replace />} />
      </Routes>
    </>
  );
}
