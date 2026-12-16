import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

let mhProjectUrl = '';

test.describe('Rentabilidad por obra', () => {
  test('Compras registra gastos de obra; sin permiso no ve márgenes', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.dana);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Rentabilidad' })).toHaveCount(0);
    await page.getByTestId('card-Obra MH').getByRole('link').click();
    mhProjectUrl = page.url();
    await page.getByRole('link', { name: 'Gastos de obra' }).click();

    const form = page.getByRole('form', { name: 'Registrar gasto' });
    await form.getByLabel('Concepto').fill('Cuadrilla de albañilería semana 50');
    await form.getByLabel('Importe MXN').fill('10,000');
    await form.getByRole('button', { name: 'Registrar gasto' }).click();
    await expect(page.getByText('Importe con hasta 6 decimales, sin comas')).toBeVisible();
    await form.getByLabel('Importe MXN').fill('10000');
    await form.getByRole('button', { name: 'Registrar gasto' }).click();
    const table = page.getByTestId('expenses-table');
    await expect(table).toContainText('10,000.00');

    // Un gasto equivocado se cancela con motivo y deja de contar.
    await form.getByLabel('Categoría').selectOption('fletes');
    await form.getByLabel('Concepto').fill('Flete duplicado');
    await form.getByLabel('Importe MXN').fill('800');
    await form.getByRole('button', { name: 'Registrar gasto' }).click();
    const row = table.getByRole('row', { name: /Flete duplicado/ });
    await row.getByRole('button', { name: 'Cancelar' }).click();
    await row.getByLabel('Motivo de cancelación').fill('capturado dos veces');
    await row.getByRole('button', { name: 'Confirmar' }).click();
    await expect(table).toContainText('Cancelado: capturado dos veces');

    await page.goto('/rentabilidad');
    await expect(page.getByRole('alert')).toContainText('La rentabilidad solo la ven administradores');
  });

  test('con permiso: costo real = compras recibidas + gastos de Nexus, con gráficas', async ({ page }, info) => {
    const s = seed();
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await page.getByRole('link', { name: 'Rentabilidad' }).click();
    const row = page.getByTestId('prof-Obra MH');
    // 2,304.00 de la OC recibida + 10,000.00 de mano de obra; el flete cancelado y los
    // eventos de Contrataciones no cuentan.
    await expect(row.getByRole('cell').nth(4)).toHaveText('12,304.00');
    await expect(row.getByRole('cell').nth(2)).toHaveText('150,000.00');
    await expect(row.getByRole('cell').nth(6)).toHaveText('137,696.00');
    await expect(row.getByRole('cell').nth(7)).toHaveText('91.80 %');
    await expect(row).toContainText('Costo proyectado sobre presupuesto');
    await expect(page.locator('.chart-card svg').first()).toBeVisible();
    await page.screenshot({ path: info.outputPath('rentabilidad.png'), fullPage: true });

    await row.getByRole('link', { name: 'Obra MH' }).click();
    await expect(page.getByTestId('detail-costo')).toContainText('12,304.00');
    await expect(page.getByTestId('months-table')).toContainText('12,304.00');
    await expect(page.locator('.chart-card svg')).toHaveCount(2);
    await page.waitForTimeout(600);
    // Ventas ve los gastos pero no los captura.
    await expect(page.getByTestId('expenses-table')).toContainText('Cuadrilla de albañilería');
    await expect(page.getByRole('form', { name: 'Registrar gasto' })).toHaveCount(0);
    await page.screenshot({ path: info.outputPath('rentabilidad-obra.png'), fullPage: true });

    await page.getByRole('combobox', { name: 'Tema' }).selectOption('light');
    await expect(page.locator('.chart-card svg')).toHaveCount(2);
    await page.waitForTimeout(600); // fin de la animación de la gráfica
    await page.screenshot({ path: info.outputPath('rentabilidad-obra-claro.png'), fullPage: true });
    await page.getByRole('combobox', { name: 'Tema' }).selectOption('dark');
  });

  test('Operaciones no ve rentabilidad', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.beto);
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Rentabilidad' })).toHaveCount(0);
    await page.goto('/rentabilidad');
    await expect(page.getByRole('alert')).toContainText('La rentabilidad solo la ven administradores');
  });

  test('la rentabilidad de una obra de MH no existe desde CFN', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.carla);
    await chooseCompany(page, RFC.cfn);
    await page.goto(mhProjectUrl.replace('/obras/', '/rentabilidad/'));
    await expect(page.getByRole('alert')).toHaveText('No existe en la razón social activa.');
    await page.getByRole('link', { name: 'Rentabilidad' }).click();
    await expect(page.getByTestId('profitability-table')).not.toContainText('Obra MH');
  });

  test('sin desbordamiento a 320 px', async ({ page }) => {
    const s = seed();
    await page.setViewportSize({ width: 320, height: 900 });
    await login(page, s.tokens.ana);
    await chooseCompany(page, RFC.mh);
    await page.goto(mhProjectUrl.replace('/obras/', '/rentabilidad/'));
    await expect(page.getByTestId('detail-costo')).toBeVisible();
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(overflow).toBeLessThanOrEqual(0);
  });
});
