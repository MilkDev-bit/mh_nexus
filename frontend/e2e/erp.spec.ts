import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe('Aislamiento por razón social', () => {
  test('el selector solo ofrece empresas con membresía vigente, con RFC', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    const options = page.getByTestId('company-selector').locator('option:not([value=""])');
    await expect(options).toHaveCount(2);
    await expect(options.filter({ hasText: RFC.mh })).toHaveCount(1);
    await expect(options.filter({ hasText: RFC.mjgv })).toHaveCount(1);
    await expect(options.filter({ hasText: RFC.cfn })).toHaveCount(0);
  });

  test('una membresía revocada no aparece (Carla: revocada en MH, vigente en CFN)', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.carla);
    const options = page.getByTestId('company-selector').locator('option:not([value=""])');
    await expect(options).toHaveCount(1);
    await expect(options.first()).toContainText(RFC.cfn);
  });

  test('cambiar de empresa purga la caché y pide datos con el nuevo X-Company-Id', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByTestId('card-Obra MH')).toBeVisible();

    const req = page.waitForRequest(
      (r) => r.url().endsWith('/api/v1/projects') && r.headers()['x-company-id'] === s.companies.mjgv,
    );
    await chooseCompany(page, RFC.mjgv);
    await req;
    await expect(page.getByTestId('card-Obra MJGV')).toBeVisible();
    await expect(page.getByTestId('card-Obra MH')).toHaveCount(0);

    // Volver a MH no reutiliza nada en caché: vuelve a pedir con el id de MH.
    const back = page.waitForRequest(
      (r) => r.url().endsWith('/api/v1/projects') && r.headers()['x-company-id'] === s.companies.mh,
    );
    await chooseCompany(page, RFC.mh);
    await back;
    await expect(page.getByTestId('card-Obra MJGV')).toHaveCount(0);
  });

  test('un enlace a un registro de otra empresa responde "no existe"', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mjgv);
    await page.getByTestId('card-Obra MJGV').getByRole('link').click();
    const mjgvUrl = page.url();
    await chooseCompany(page, RFC.mh);
    await page.goto(mjgvUrl);
    await expect(page.getByRole('alert')).toHaveText('No existe en la razón social activa.');
  });
});

test.describe('Operaciones', () => {
  test('Operaciones arrastra una obra en el Kanban y persiste', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.beto);
    await chooseCompany(page, RFC.mh);
    const card = page.getByTestId('card-Obra MH');
    const target = page.getByTestId('col-wm_activas');
    const from = await card.boundingBox();
    const to = await target.boundingBox();
    if (!from || !to) throw new Error('sin cajas');
    await page.mouse.move(from.x + 20, from.y + from.height - 10);
    await page.mouse.down();
    await page.mouse.move(to.x + to.width / 2, to.y + 80, { steps: 12 });
    await page.mouse.up();
    await expect(target.getByTestId('card-Obra MH')).toBeVisible();
    await page.reload();
    await expect(page.getByTestId('col-wm_activas').getByTestId('card-Obra MH')).toBeVisible();
  });

  test('Ventas no puede mover tarjetas', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByText('Solo Operaciones puede mover tarjetas.')).toBeVisible();
  });

  test('Explosión: Operaciones no ve costos; con CAN_VIEW_PROFITABILITY sí', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.beto);
    await chooseCompany(page, RFC.mh);
    await page.getByTestId('card-Obra MH').getByRole('link').click();
    await expect(page.getByTestId('costs-hidden')).toBeVisible();
    await expect(page.getByRole('columnheader', { name: 'Costo unitario' })).toHaveCount(0);

    // Agregar partida con validación Zod.
    await page.getByRole('button', { name: 'Agregar partida' }).click();
    await expect(page.getByText('Requerido').first()).toBeVisible();
    const form = page.getByRole('form', { name: 'Agregar partida' });
    await form.getByLabel('Descripción').fill('Varilla 3/8');
    await form.getByLabel('Unidad').fill('pza');
    await form.getByLabel('Cantidad').fill('120');
    await form.getByRole('button', { name: 'Agregar partida' }).click();
    await expect(page.getByTestId('explosion-table').getByRole('cell', { name: 'Varilla 3/8' })).toBeVisible();

    await page.getByRole('button', { name: 'Agregar partida' }).waitFor();
    const url = page.url();
    await page.evaluate(() => sessionStorage.clear());
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await page.goto(url);
    await expect(page.getByRole('columnheader', { name: 'Costo unitario' })).toBeVisible();
    await expect(page.getByTestId('presupuestado')).toHaveText('2,304.00');
  });
});

test.describe('Ventas', () => {
  test('cotización: validación, subtotal en vivo, alta y confirmación', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await page.getByRole('link', { name: 'Ventas' }).click();
    await page.getByRole('link', { name: 'Nueva cotización' }).click();

    await page.getByRole('button', { name: 'Guardar cotización' }).click();
    await expect(page.getByText('Elige un cliente')).toBeVisible();
    await expect(page.getByText('Indica la obra')).toBeVisible();

    await page.getByLabel('Cliente', { exact: true }).selectOption({ label: 'Cliente MH' });
    await page.getByLabel('Nombre del proyecto u obra').fill('Tienda Walmart 1234');
    await page.getByLabel('Descripción', { exact: true }).fill('Obra civil');
    await page.getByLabel('Cantidad', { exact: true }).fill('2');
    await page.getByLabel('Precio unitario', { exact: true }).fill('12500.00');
    await expect(page.getByLabel('Subtotal partida 1')).toHaveText('25,000.00');
    await page.getByLabel('Precio unitario', { exact: true }).fill('12,500');
    await page.getByRole('button', { name: 'Guardar cotización' }).click();
    await expect(page.getByText('Número con hasta 6 decimales')).toBeVisible();
    await page.getByLabel('Precio unitario', { exact: true }).fill('12500.00');
    await page.getByRole('button', { name: 'Guardar cotización' }).click();

    await expect(page.getByRole('heading', { name: 'Cotización S00002' })).toBeVisible();
    await expect(page.getByTestId('order-total')).toHaveText('29,000.00 MXN');
    await page.getByRole('button', { name: 'Confirmar orden de venta' }).click();
    await expect(page.getByTestId('order-status')).toHaveText('Orden de venta');

    await page.getByRole('button', { name: 'Crear obra ligada a S00002' }).click();
    await expect(page.getByRole('heading', { name: /Explosión de Insumos/ })).toBeVisible();
  });
});

test.describe('Diseño responsivo y temas', () => {
  for (const width of [320, 768, 1920]) {
    for (const theme of ['dark', 'light', 'contrast'] as const) {
      test(`sin desbordamiento horizontal a ${width}px, tema ${theme}`, async ({ page }, info) => {
        const s = seed();
        await page.setViewportSize({ width, height: 900 });
        await page.addInitScript((t) => localStorage.setItem('mh.ui.theme', t), theme);
        await login(page, s.tokens.ana);
        await chooseCompany(page, RFC.mh);
        await expect(page.getByTestId('card-Obra MH')).toBeVisible();
        const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(overflow).toBeLessThanOrEqual(0);
        await page.screenshot({ path: info.outputPath(`kanban-${width}-${theme}.png`), fullPage: true });
      });
    }
  }
});
