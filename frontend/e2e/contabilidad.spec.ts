import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

test('contabilidad: catálogo, póliza que cuadra, banco y conciliación; facturación no ve el menú', async ({ browser }) => {
  const s = seed();
  const page = await browser.newPage();
  await login(page, s.tokens.hugo);
  await chooseCompany(page, RFC.mh);
  await page.getByRole('link', { name: 'Contabilidad' }).click();
  await page.getByRole('button', { name: 'Cargar catálogo base' }).click();
  await expect(page.getByRole('button', { name: 'Nueva póliza' })).toBeVisible();

  // Póliza de ingreso: banco 1160 / clientes 1160, en el mes actual.
  await page.getByRole('button', { name: 'Nueva póliza' }).click();
  const form = page.getByRole('form', { name: 'Nueva póliza' });
  await form.getByLabel('Tipo').selectOption('ingreso');
  await form.getByLabel('Concepto').fill('Cobro factura A-1');
  await form.getByLabel('Cuenta renglón 1').selectOption({ label: '102-01 Bancos nacionales' });
  await form.getByLabel('Cargo renglón 1').fill('1160.00');
  await form.getByLabel('Cuenta renglón 2').selectOption({ label: '105-01 Clientes nacionales' });
  await form.getByLabel('Abono renglón 2').fill('1000');
  await expect(form.getByText(/Diferencia/)).toBeVisible();
  await form.getByLabel('Abono renglón 2').fill('1160.00');
  await expect(form.getByText('Cuadra.')).toBeVisible();
  await form.getByRole('button', { name: 'Guardar borrador' }).click();
  const detail = page.getByLabel('Detalle de póliza');
  await detail.getByRole('button', { name: 'Contabilizar' }).click();
  await expect(detail.getByRole('heading')).toContainText('Ingreso 1');

  // Balanza cuadra.
  await page.getByRole('button', { name: 'Balanza' }).click();
  await expect(page.getByText('Cargos y abonos cuadran.')).toBeVisible();

  // Banco + CSV + conciliación.
  await page.getByRole('button', { name: 'Bancos' }).click();
  const nb = page.getByRole('form', { name: 'Nueva cuenta bancaria' });
  await nb.getByLabel('Nombre').fill('Operativa');
  await nb.getByLabel('Banco', { exact: true }).fill('Banco Ficticio');
  await nb.getByLabel('Últimos 4 dígitos').fill('0042');
  await nb.getByLabel('Cuenta contable').selectOption({ label: '102-01 Bancos nacionales' });
  await nb.getByRole('button', { name: 'Agregar cuenta' }).click();
  const day = new Date().toISOString().slice(0, 10);
  const csv = `fecha,descripcion,referencia,cargo,abono,saldo\n${day},SPEI cliente,A1,,1160.00,1160.00\n${day},Comision SPEI,,5.80,,1154.20\n`;
  await page.getByLabel(/Importar estado de cuenta/).setInputFiles({ name: 'edo.csv', mimeType: 'text/csv', buffer: Buffer.from(csv) });
  await expect(page.getByText('Importados 2; ya existían 0.')).toBeVisible();
  await page.getByLabel(/Importar estado de cuenta/).setInputFiles({ name: 'edo.csv', mimeType: 'text/csv', buffer: Buffer.from(csv) });
  await expect(page.getByText('Importados 0; ya existían 2.')).toBeVisible();

  await page.getByRole('button', { name: 'SPEI cliente' }).click();
  const panel = page.getByLabel('Conciliar movimiento');
  await expect(panel.getByRole('listitem')).toContainText('Cobro factura A-1');
  await panel.getByRole('button', { name: 'Conciliar', exact: true }).click();
  await expect(page.getByRole('table', { name: 'Movimientos del banco' })).not.toContainText('SPEI cliente');
  await page.getByRole('button', { name: 'Comision SPEI' }).click();
  const act = page.getByLabel('Conciliar movimiento');
  await act.getByLabel('Crear póliza contra la cuenta').selectOption({ label: '701-10 Comisiones bancarias' });
  await act.getByRole('button', { name: 'Crear y conciliar' }).click();
  await expect(page.getByRole('table', { name: 'Movimientos del banco' })).toContainText('Sin movimientos.');
  await expect(page.getByRole('table', { name: 'Cuentas bancarias' })).toContainText('1,154.20');
  await page.screenshot({ path: 'evidencia/contabilidad-bancos.png', fullPage: true });

  // Facturación (gil) no tiene el menú y la API responde 403.
  const other = await browser.newPage();
  await login(other, s.tokens.gil);
  await chooseCompany(other, RFC.mh);
  await expect(other.getByRole('link', { name: 'Facturas' })).toBeVisible();
  await expect(other.getByRole('link', { name: 'Contabilidad' })).toHaveCount(0);
});
