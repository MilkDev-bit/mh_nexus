import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

// Flujo encadenado sobre la misma base: se ejecuta en orden.
test.describe.configure({ mode: 'serial' });

const cfdi = (uuid: string, receiver: string, subtotal: string) => `<?xml version="1.0" encoding="UTF-8"?>
<cfdi:Comprobante xmlns:cfdi="http://www.sat.gob.mx/cfd/4" xmlns:tfd="http://www.sat.gob.mx/TimbreFiscalDigital"
  Version="4.0" TipoDeComprobante="I" SubTotal="${subtotal}" Total="${subtotal}" Moneda="MXN">
  <cfdi:Emisor Rfc="PFI200101AA1"/><cfdi:Receptor Rfc="${receiver}"/>
  <cfdi:Complemento><tfd:TimbreFiscalDigital UUID="${uuid}"/></cfdi:Complemento>
</cfdi:Comprobante>`;

let poUrl = '';

test.describe('Compras', () => {
  test('Compras genera la requisición desde faltantes y no puede aprobar la suya', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.dana);
    await chooseCompany(page, RFC.mh);
    await page.getByTestId('card-Obra MH').getByRole('link').click();
    const exec = page.getByTestId('execution');
    await expect(exec.getByTestId('exec-10').getByTestId('pending')).toHaveText('12.5');
    await expect(exec.getByRole('columnheader', { name: 'Pendiente $' })).toBeVisible();

    const generate = exec.getByRole('button', { name: 'Generar requisición desde faltantes' });
    await expect(generate).toBeDisabled();
    await exec.getByLabel('Proveedor').selectOption({ label: 'Proveedor MH · PFI200101AA1' });
    await generate.click();

    await expect(page.getByRole('heading', { name: /P00001 · Proveedor MH/ })).toBeVisible();
    await expect(page.getByTestId('po-status')).toHaveText('Borrador');
    await expect(page.getByRole('button', { name: 'Aprobar' })).toBeDisabled();
    await expect(page.getByTestId('maker-checker')).toBeVisible();
    poUrl = page.url();
  });

  test('otra persona aprueba, recibe y concilia el XML del proveedor', async ({ page }, info) => {
    const s = seed();
    await login(page, s.tokens.eli);
    await chooseCompany(page, RFC.mh);
    await page.goto(poUrl);
    await page.getByRole('button', { name: 'Aprobar' }).click();
    await expect(page.getByTestId('po-status')).toHaveText('Aprobada');

    const recv = page.getByRole('form', { name: 'Registrar recepción' });
    const qty = recv.getByLabel(/pendiente 12\.5 saco/);
    await qty.fill('5,0');
    await expect(recv.getByRole('button', { name: 'Recibir' })).toBeDisabled();
    await qty.fill('5');
    await recv.getByRole('button', { name: 'Recibir' }).click();
    await expect(page.getByTestId('po-status')).toHaveText('Recibida parcial');
    await recv.getByLabel(/pendiente 7\.5 saco/).waitFor();
    await recv.getByRole('button', { name: 'Recibir' }).click();
    await expect(page.getByTestId('po-status')).toHaveText('Recibida');
    await expect(page.getByRole('form', { name: 'Registrar recepción' })).toHaveCount(0);

    // XML dirigido a otra razón social: rechazado.
    const file = page.getByLabel('Archivo XML');
    await file.setInputFiles({
      name: 'otra.xml',
      mimeType: 'application/xml',
      buffer: Buffer.from(cfdi('22222222-3333-4444-8555-666666666666', RFC.mjgv, '2304.00')),
    });
    await expect(page.getByRole('alert')).toContainText('el_receptor_no_es_la_razon_social_activa');

    await file.setInputFiles({
      name: 'factura.xml',
      mimeType: 'application/xml',
      buffer: Buffer.from(cfdi('11111111-2222-4333-8444-555555555555', RFC.mh, '2304.00')),
    });
    await expect(page.getByRole('status')).toHaveText('XML conciliado contra lo recibido.');
    const inv = page.getByTestId('invoices');
    await expect(inv.getByText('Conciliada')).toBeVisible();
    await expect(inv.getByText('SAT: sin verificar')).toBeVisible();
    await page.screenshot({ path: info.outputPath('compras-oc.png'), fullPage: true });

    await page.getByRole('link', { name: 'Obra MH' }).click();
    const row = page.getByTestId('execution').getByTestId('exec-10');
    await expect(row.getByTestId('pending')).toHaveText('0');
    await expect(row.getByRole('cell').nth(4)).toHaveText('12.5');
    await expect(page.getByTestId('exec-totals')).toContainText('2,304.00');
    await page.getByTestId('execution').screenshot({ path: info.outputPath('explosion-ejecucion.png') });
  });

  test('Operaciones ve cantidades sin importes y no compra', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.beto);
    await chooseCompany(page, RFC.mh);
    await page.getByTestId('card-Obra MH').getByRole('link').click();
    const exec = page.getByTestId('execution');
    await expect(exec.getByTestId('exec-10').getByRole('cell').nth(4)).toHaveText('12.5');
    await expect(exec.getByRole('columnheader', { name: 'Pendiente $' })).toHaveCount(0);
    await expect(exec.getByRole('button', { name: /requisición/ })).toHaveCount(0);
    await expect(page.getByTestId('exec-totals')).toHaveCount(0);

    await page.getByRole('link', { name: 'Compras' }).click();
    await expect(page.getByRole('alert')).toHaveText('No tienes permiso para esta acción en la razón social activa.');
    await page.goto(poUrl);
    await expect(page.getByRole('alert')).toHaveText('No tienes permiso para esta acción en la razón social activa.');
  });

  test('la OC de MH no existe con otra razón social activa', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.carla);
    await chooseCompany(page, RFC.cfn);
    await page.goto(poUrl);
    await expect(page.getByRole('alert')).toHaveText('No existe en la razón social activa.');
    await page.getByRole('link', { name: 'Compras' }).click();
    await expect(page.getByTestId('purchases-table')).not.toContainText('P00001');
  });
});
