import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

// Paquete ficticio como el que genera tools/odoo_export.py.
function pkg(): string {
  return JSON.stringify({
    format: 'mh-odoo-v1',
    company_vat: RFC.mh,
    exported_at: '2026-12-10T12:00:00Z',
    partners: [{ odoo_id: 7, name: 'Cadena Ficticia E2E', vat: 'CFI010101AB1', fiscal_regime: '601', zip: '64000', customer: true }],
    projects: [
      { odoo_id: 30, name: 'Remodelación Tienda Apodaca E2E', stage: 'WM Activas', active: true, sale_order_odoo_id: null,
        lines: [{ sequence: 10, description: 'Cemento gris', unit: 'bulto', quantity: '40', unit_cost: '215.50' }] },
      { odoo_id: 31, name: 'Bodega Santa Catarina E2E', stage: 'Obras Terminadas MH', active: false, sale_order_odoo_id: null, lines: [] },
    ],
    sale_orders: [
      { odoo_id: 500, name: 'S09412', partner_odoo_id: 7, state: 'sale', date: '2026-03-01', currency: 'MXN',
        client_order_ref: null, project_name: 'Remodelación tienda Apodaca E2E', project_odoo_id: null,
        lines: [{ description: 'Remodelación', unit: 'servicio', quantity: '1', unit_price: '100000', tax_rate: '0.16' }] },
    ],
    invoices: [
      { odoo_id: 900, name: 'INV/2026/0007', move_type: 'out_invoice', state: 'posted', partner_odoo_id: 7,
        invoice_date: '2026-04-01', currency: 'MXN', amount_untaxed: '50000.00', amount_tax: '8000.00',
        amount_total: '58000.00', amount_residual: '8000.00', payment_state: 'partial',
        cfdi_uuid: '1A1B2C3D-4E5F-4061-8273-94A5B6C7D8E9', cfdi_usage: 'G03', invoice_origin: null,
        project_odoo_id: null, project_name: null },
    ],
    expenses: [],
  });
}

test('migración de Odoo: admin prepara, corrige un enlace de obra e importa', async ({ browser }) => {
  const s = seed();

  // Ventas no ve el migrador.
  const ana = await browser.newPage();
  await login(ana, s.tokens.ana);
  await chooseCompany(ana, RFC.mh);
  await expect(ana.getByRole('link', { name: 'Migración Odoo' })).toHaveCount(0);
  await ana.close();

  const page = await browser.newPage();
  await login(page, s.tokens.fer);
  await chooseCompany(page, RFC.mh);
  await page.getByRole('link', { name: 'Migración Odoo' }).click();
  await page.getByLabel('Paquete de Odoo (JSON)').setInputFiles({
    name: 'odoo.json', mimeType: 'application/json', buffer: Buffer.from(pkg()),
  });
  await expect(page.getByText('Lote preparado.')).toBeVisible();

  const detail = page.getByLabel('Detalle del lote');
  const recs = detail.getByRole('table', { name: 'Registros del lote' });
  // El enlazador propone la obra por nombre parecido.
  const so = detail.getByLabel('Obra para S09412');
  await expect(so.locator('option:checked')).toHaveText('Remodelación Tienda Apodaca E2E');
  await expect(recs).toContainText('nombre');
  // La factura no trae obra: se enlaza a mano.
  const inv = detail.getByLabel('Obra para INV/2026/0007');
  await expect(inv.locator('option:checked')).toHaveText('Sin obra');
  await inv.selectOption({ label: 'Bodega Santa Catarina E2E' });
  await expect(detail.getByText('Propuesto por')).toHaveCount(1);

  // Importar exige confirmar la revisión.
  const go = detail.getByRole('button', { name: 'Importar a Nexus' });
  await expect(go).toBeDisabled();
  await detail.getByLabel('Revisé los enlaces de obra y los problemas').check();
  await go.click();
  const result = detail.getByRole('table', { name: 'Resultado de la importación' });
  await expect(result).toContainText('Facturas históricas');
  await expect(page.getByRole('table', { name: 'Lotes de migración' })).toContainText('Importado');
  await expect(recs).toContainText('Creado');
  await expect(recs).toContainText('Bodega Santa Catarina E2E');

  // La obra importada aparece en Nexus.
  await page.getByRole('link', { name: 'Obras' }).click();
  await expect(page.getByText('Remodelación Tienda Apodaca E2E').first()).toBeVisible();
});
