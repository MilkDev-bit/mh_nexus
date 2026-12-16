import { createHmac } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

const API = `http://127.0.0.1:${process.env.E2E_API_PORT ?? '18081'}`;
let keyId = '';
let secret: Buffer = Buffer.alloc(0);

/** Emula al sistema emisor (p. ej. contrataciones-mh) firmando un evento. */
async function sendEvent(request: APIRequestContext, eventId: string, obra: string, qty: string) {
  const body = JSON.stringify({
    event_id: eventId,
    event_type: 'inventory.issued',
    data: { obra_id: obra, sku: 'CEM-50', description: 'Cemento 50 kg', unit: 'saco', quantity: qty },
  });
  const ts = Math.floor(Date.now() / 1000).toString();
  const sig = `v1=${createHmac('sha256', secret).update(`${ts}.${body}`).digest('hex')}`;
  return request.post(`${API}/api/v1/webhooks/inbound`, {
    data: body,
    headers: { 'content-type': 'application/json', 'x-mh-key-id': keyId, 'x-mh-timestamp': ts, 'x-mh-signature': sig },
  });
}

test.describe('Conectores', () => {
  test('admin genera una llave y el secreto se muestra una sola vez', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.fer);
    await chooseCompany(page, RFC.mh);
    await page.getByRole('link', { name: 'Conectores' }).click();
    await page.getByLabel('Sistema').selectOption('contrataciones-mh');
    await page.getByRole('button', { name: 'Generar llave' }).click();

    const once = page.getByTestId('secret-once');
    await expect(once).toBeVisible();
    keyId = (await page.getByTestId('new-key-id').textContent()) ?? '';
    const raw = (await page.getByTestId('new-secret').textContent()) ?? '';
    expect(keyId).toMatch(/^ck_/);
    expect(raw).toMatch(/^whsec_/);
    secret = Buffer.from(raw.slice('whsec_'.length), 'base64url');

    await once.getByRole('button', { name: 'Ya lo guardé' }).click();
    await expect(once).toHaveCount(0);
    await expect(page.getByText(raw)).toHaveCount(0);
    await expect(page.getByTestId('keys-table')).toContainText('Vigente');

    // Una segunda llave vigente para el mismo sistema se rechaza.
    await page.getByRole('button', { name: 'Generar llave' }).click();
    await expect(page.getByRole('alert')).toContainText('ya_existe_una_llave_vigente');
  });

  test('eventos firmados quedan como registro y no cuentan en la Explosión', async ({ page, request }, info) => {
    const ok = await sendEvent(request, 'e2e-inv-1', 'OBRA-MH-1', '4');
    expect(ok.status()).toBe(202);
    expect((await ok.json()).status).toBe('ignored');
    const dup = await sendEvent(request, 'e2e-inv-1', 'OBRA-MH-1', '4');
    expect(dup.status()).toBe(200);
    expect((await dup.json()).status).toBe('duplicate:ignored');

    const s = seed();
    await login(page, s.tokens.fer);
    await chooseCompany(page, RFC.mh);
    await page.goto('/conectores');
    await expect(page.getByTestId('inbox-e2e-inv-1')).toContainText('Solo registro');
    await expect(page.getByTestId('inbox-table').getByRole('row')).toHaveCount(2);
    await expect(page.getByTestId('outbox')).toContainText('purchase_order.approved');
    await page.screenshot({ path: info.outputPath('conectores.png'), fullPage: true });

    // La entrega de 4 sacos no aparece como salida en la obra.
    await page.evaluate(() => sessionStorage.clear());
    await login(page, s.tokens.dana);
    await chooseCompany(page, RFC.mh);
    await page.getByTestId('card-Obra MH').getByRole('link').click();
    await expect(page.getByTestId('execution').getByTestId('exec-10').getByRole('cell').nth(5)).toHaveText('0');
  });

  test('Ventas no ve ni usa conectores', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Ventas' })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Conectores' })).toHaveCount(0);
    await page.goto('/conectores');
    await expect(page.getByRole('alert')).toHaveText('Solo un administrador de la razón social activa gestiona conectores.');
  });

  test('revocar corta el acceso de inmediato', async ({ page, request }) => {
    const s = seed();
    await login(page, s.tokens.fer);
    await chooseCompany(page, RFC.mh);
    await page.goto('/conectores');
    await page.getByRole('button', { name: 'Revocar' }).click();
    await page.getByRole('button', { name: 'Confirmar revocación' }).click();
    await expect(page.getByTestId('keys-table')).toContainText('Revocada');
    const r = await sendEvent(request, 'e2e-inv-3', 'OBRA-MH-1', '1');
    expect(r.status()).toBe(401);
  });
});
