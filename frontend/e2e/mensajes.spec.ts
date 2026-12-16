import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

test('mensaje directo llega en vivo a la otra persona y no a quien no es integrante', async ({ browser }) => {
  const s = seed();
  const ana = await browser.newPage();
  await login(ana, s.tokens.ana);
  await chooseCompany(ana, RFC.mh);
  await ana.getByRole('link', { name: 'Mensajes' }).click();
  await expect(ana.getByText('En vivo')).toBeVisible();

  const beto = await browser.newPage();
  await login(beto, s.tokens.beto);
  await chooseCompany(beto, RFC.mh);
  await beto.getByRole('link', { name: 'Mensajes' }).click();
  await expect(beto.getByText('En vivo')).toBeVisible();

  // ana abre el chat directo con beto y escribe.
  await ana.getByRole('button', { name: 'Nueva conversación' }).click();
  await ana.getByRole('radio', { name: 'beto@ejemplo.test' }).check();
  await ana.getByRole('button', { name: 'Abrir' }).click();
  const texto = 'Mañana a las 7 colamos la losa <b>no es html</b>';
  await ana.getByRole('textbox', { name: 'Mensaje' }).fill(texto);
  await ana.getByRole('button', { name: 'Enviar' }).click();
  await expect(ana.getByRole('log', { name: 'Mensajes' })).toContainText(texto);

  // beto lo ve sin recargar: aparece la conversación con 1 sin leer.
  const conv = beto.getByRole('button', { name: /ana@ejemplo\.test/ });
  await expect(conv).toBeVisible({ timeout: 10_000 });
  await expect(conv.getByLabel('1 sin leer')).toBeVisible();
  await conv.click();
  await expect(beto.getByRole('log', { name: 'Mensajes' })).toContainText(texto);
  await expect(beto.locator('.msg b')).toHaveCount(0);
  // beto responde y ana lo recibe en vivo.
  await beto.getByRole('textbox', { name: 'Mensaje' }).fill('Enterado');
  await beto.keyboard.press('Enter');
  await expect(ana.getByRole('log', { name: 'Mensajes' })).toContainText('Enterado', { timeout: 10_000 });
  await ana.screenshot({ path: 'evidencia/mensajes.png', fullPage: true });

  // ana retira su mensaje: beto ve "(mensaje retirado)".
  await ana.getByRole('article').filter({ hasText: 'colamos' }).getByRole('button', { name: 'Retirar' }).click();
  await expect(beto.getByRole('log', { name: 'Mensajes' })).toContainText('(mensaje retirado)', { timeout: 10_000 });

  // dana (MH, no integrante) no ve la conversación.
  const dana = await browser.newPage();
  await login(dana, s.tokens.dana);
  await chooseCompany(dana, RFC.mh);
  await dana.getByRole('link', { name: 'Mensajes' }).click();
  await expect(dana.getByText('Aún no tienes conversaciones en esta razón social.')).toBeVisible();

  // ana cambia a MJGV: ahí no hay conversaciones.
  await chooseCompany(ana, RFC.mjgv);
  await ana.getByRole('link', { name: 'Mensajes' }).click();
  await expect(ana.getByText('Aún no tienes conversaciones en esta razón social.')).toBeVisible();
  await expect(ana.getByText('En vivo')).toBeVisible();
});
