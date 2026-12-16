import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

let invoiceUrl = '';

test.describe('Facturación CFDI 4.0 y cobranza', () => {
  test('Facturación factura el 40 % de la OV como PPD y la timbra en modo simulado', async ({ page }, info) => {
    const s = seed();
    await login(page, s.tokens.gil);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Rentabilidad' })).toHaveCount(0);
    await page.getByRole('link', { name: 'Ventas', exact: true }).click();
    await page.getByRole('link', { name: 'S00001' }).click();
    await page.getByTestId('invoice-order').click();

    await expect(page.getByTestId('pac-banner')).toContainText('Timbrado SIMULADO');
    // Régimen 601 (persona moral): los usos D (deducciones personales) no se ofrecen.
    const usos = page.getByTestId('uso-cfdi').locator('option');
    await expect(usos.filter({ hasText: 'G03' })).toHaveCount(1);
    await expect(usos.filter({ hasText: 'D01' })).toHaveCount(0);

    const row = page.getByTestId('inv-line-10');
    await row.getByLabel('Cantidad partida 10').fill('2');
    await row.getByLabel('ClaveProdServ partida 10').fill('72141100');
    await expect(page.getByText('excede lo disponible')).toBeVisible();
    await row.getByLabel('Cantidad partida 10').fill('0.4');
    await expect(row.getByLabel('ClaveUnidad partida 10')).toHaveValue('E48');
    await expect(page.getByTestId('preview-total')).toHaveText('69,600.00 MXN');
    await page.screenshot({ path: info.outputPath('nueva-factura.png'), fullPage: true });
    await page.getByRole('button', { name: 'Guardar borrador' }).click();

    await expect(page.getByTestId('invoice-status')).toHaveText('Borrador');
    await page.getByRole('button', { name: 'Timbrar (simulado)' }).click();
    await expect(page.getByTestId('invoice-status')).toHaveText('Timbrada');
    await expect(page.getByRole('heading', { level: 1 })).toContainText('Factura F1');
    await expect(page.getByRole('heading', { level: 1 })).toContainText('SIMULADO');
    await expect(page.getByTestId('invoice-uuid')).toHaveText(/^[0-9A-F-]{36}$/);
    await expect(page.getByTestId('invoice-saldo')).toHaveText('69,600.00');
    invoiceUrl = page.url();

    // El XML se descarga con autenticación (sin token en la URL).
    const dl = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Descargar XML' }).click();
    expect((await dl).suggestedFilename()).toBe('F1_CFI010101AB1.xml');
    await page.screenshot({ path: info.outputPath('factura.png'), fullPage: true });
  });

  test('cobro parcial con REP; con cobro vigente la factura no se cancela', async ({ page }, info) => {
    const s = seed();
    await login(page, s.tokens.gil);
    await chooseCompany(page, RFC.mh);
    await page.getByRole('link', { name: 'Cobranza' }).click();
    await expect(page.getByTestId('tile-cxc')).toContainText('69,600.00');

    const form = page.getByRole('form', { name: 'Registrar cobro' });
    await form.getByLabel('Fecha y hora del pago (hora del centro)').fill('2026-12-15T11:00');
    await form.getByLabel('Referencia / número de operación').fill('SPEI-001');
    await form.getByLabel('Aplicar a F1').fill('80000');
    await expect(form.getByText('excede el saldo')).toBeVisible();
    await form.getByLabel('Aplicar a F1').fill('34800');
    await expect(form.getByTestId('payment-total')).toHaveText('34,800.00');
    await form.getByRole('button', { name: 'Registrar cobro' }).click();
    await expect(page.getByRole('status')).toContainText('Emite el REP antes del');

    const row = page.getByTestId('payment-SPEI-001');
    await expect(row.getByTestId('rep-status')).toHaveText('REP pendiente');
    // Hora del centro, aunque el navegador esté en otra zona; el REP vence el 5 de enero.
    await expect(row).toContainText('15 dic 2026, 11:00');
    await expect(row).toContainText('Vence 5 ene 2027');
    await row.getByRole('button', { name: 'Emitir REP (simulado)' }).click();
    await expect(row.getByTestId('rep-status')).toHaveText('REP timbrado');
    await expect(row).toContainText('SIMULADO');
    await expect(page.getByTestId('tile-cxc')).toContainText('34,800.00');
    await page.screenshot({ path: info.outputPath('cobranza.png'), fullPage: true });

    await page.goto(invoiceUrl);
    await expect(page.getByTestId('invoice-saldo')).toHaveText('34,800.00');
    await expect(page.getByRole('button', { name: 'Cancelar…' })).toBeDisabled();
  });

  test('Ventas consulta sin acciones; la rentabilidad ya muestra facturado y cobrado', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Cobranza' })).toHaveCount(0);
    await page.getByRole('link', { name: 'Facturas' }).click();
    await page.getByRole('link', { name: 'F1' }).click();
    await expect(page.getByTestId('invoice-status')).toHaveText('Timbrada');
    await expect(page.getByRole('button', { name: /Timbrar|Cancelar/ })).toHaveCount(0);

    await page.getByRole('link', { name: 'Rentabilidad' }).click();
    await expect(page.getByTestId('tile-facturado')).toContainText('60,000.00');
    await expect(page.getByTestId('tile-cobrado')).toContainText('30,000.00');
    await expect(page.getByTestId('tile-por-cobrar')).toContainText('34,800.00');
  });

  test('otra razón social y Operaciones no ven facturas', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.carla);
    await chooseCompany(page, RFC.cfn);
    await page.goto(invoiceUrl);
    await expect(page.getByRole('alert')).toHaveText('No existe en la razón social activa.');

    await page.evaluate(() => sessionStorage.clear());
    await login(page, s.tokens.beto);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Facturas' })).toHaveCount(0);
    await page.goto('/facturas');
    await expect(page.getByRole('alert')).toContainText('No tienes permiso');
  });
});
