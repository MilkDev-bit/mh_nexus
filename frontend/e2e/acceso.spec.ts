import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed, totp } from './seed';

// Alta por admin → primer acceso con contraseña temporal → contraseña nueva →
// alta de app autenticadora → códigos de recuperación → sesión real.
test.describe.serial('Inicio de sesión real con MFA', () => {
  const email = 'paula@ejemplo.test';
  const password = 'mañana llueve sobre la sierra';
  let temp = '';
  let recovery: string[] = [];

  test('un admin da de alta a una persona y ve la contraseña temporal una vez', async ({ page }) => {
    const s = seed();
    await login(page, s.tokens.fer);
    await chooseCompany(page, RFC.mh);
    await page.getByRole('link', { name: 'Usuarios' }).click();
    await page.getByLabel('Correo').fill(email);
    await page.getByLabel('Nombre').fill('Paula Ficticia');
    await page.getByLabel('Rol').selectOption('sales');
    await page.getByRole('button', { name: 'Agregar' }).click();
    temp = (await page.getByTestId('temp-password').textContent()) ?? '';
    expect(temp).toMatch(/^[2-9A-HJKMNP-Z]{4}(-[2-9A-HJKMNP-Z]{4}){3}$/);
    await page.screenshot({ path: 'evidencia/usuarios-alta.png', fullPage: true });
    await page.getByRole('button', { name: 'Entendido' }).click();
    await expect(page.getByTestId('temp-once')).toHaveCount(0);
    const row = page.getByTestId('members-table').getByRole('row', { name: /Paula Ficticia/ });
    await expect(row).toContainText('Pendiente de primer acceso');
    await expect(row).toContainText('Ventas');
    // (No se pulsa «Salir» aquí: revocaría el token de semilla de fer que
    // usan otras pruebas. «Salir» se prueba con la sesión real de Paula.)
  });

  test('primer acceso: contraseña nueva, app autenticadora y códigos de recuperación', async ({ page }) => {
    await page.goto('/');
    await page.getByLabel('Correo').fill(email);
    await page.getByLabel('Contraseña').fill('no es la contraseña');
    await page.getByRole('button', { name: 'Continuar' }).click();
    await expect(page.getByRole('alert')).toContainText('Correo o contraseña incorrectos');
    await page.screenshot({ path: 'evidencia/login.png' });

    await page.getByLabel('Contraseña').fill(temp);
    await page.getByRole('button', { name: 'Continuar' }).click();
    await expect(page.getByRole('heading', { name: 'Crea tu contraseña' })).toBeVisible();
    await page.getByLabel('Contraseña nueva', { exact: true }).fill('paula1234567');
    await page.getByLabel('Repite la contraseña nueva').fill('paula1234567');
    await page.getByRole('button', { name: 'Guardar y continuar' }).click();
    await expect(page.getByRole('alert')).toContainText('No uses tu correo');
    await page.getByLabel('Contraseña nueva', { exact: true }).fill(password);
    await page.getByLabel('Repite la contraseña nueva').fill(password);
    await page.getByRole('button', { name: 'Guardar y continuar' }).click();

    await expect(page.getByRole('heading', { name: 'Activa tu segundo factor' })).toBeVisible();
    await expect(page.getByAltText('Código QR para tu app autenticadora')).toBeVisible();
    await page.getByText('¿No puedes escanear?').click();
    const secret = ((await page.getByTestId('totp-secret').textContent()) ?? '').replace(/\s+/g, '');
    expect(secret).toMatch(/^[A-Z2-7]{32}$/);
    await page.screenshot({ path: 'evidencia/alta-mfa.png' });
    await page.getByLabel('Código de 6 dígitos').fill('000000');
    await page.getByRole('button', { name: 'Activar' }).click();
    await expect(page.getByRole('alert')).toContainText('Código incorrecto');
    await page.getByLabel('Código de 6 dígitos').fill(totp(secret));
    await page.getByRole('button', { name: 'Activar' }).click();

    await expect(page.getByRole('heading', { name: 'Guarda tus códigos de recuperación' })).toBeVisible();
    recovery = await page.getByTestId('recovery-codes').locator('code').allTextContents();
    expect(recovery).toHaveLength(10);
    await page.screenshot({ path: 'evidencia/codigos-recuperacion.png' });
    await page.getByRole('button', { name: 'Ya los guardé, entrar' }).click();

    await expect(page.getByTestId('me-name')).toHaveText('Paula Ficticia');
    await chooseCompany(page, RFC.mh);
    await expect(page.getByRole('link', { name: 'Ventas' })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Usuarios' })).toHaveCount(0);
    // Solo ve la razón social donde tiene membresía.
    await expect(page.getByTestId('company-selector').locator('option', { hasText: RFC.cfn })).toHaveCount(0);
    await page.getByRole('button', { name: 'Salir' }).click();
    await expect(page.getByRole('heading', { name: 'Iniciar sesión' })).toBeVisible();
  });

  test('siguiente acceso pide el segundo factor; un código de recuperación sirve una vez', async ({ page }) => {
    for (const attempt of [0, 1]) {
      await page.goto('/');
      await page.getByLabel('Correo').fill(email);
      await page.getByLabel('Contraseña').fill(password);
      await page.getByRole('button', { name: 'Continuar' }).click();
      await expect(page.getByRole('heading', { name: 'Verificación en dos pasos' })).toBeVisible();
      await page.getByRole('button', { name: /Perdí mi teléfono/ }).click();
      await page.getByLabel('Código de recuperación').fill(recovery[0] ?? '');
      await page.getByRole('button', { name: 'Verificar' }).click();
      if (attempt === 0) {
        await expect(page.getByTestId('me-name')).toContainText('Paula Ficticia');
        await page.getByRole('button', { name: 'Salir' }).click();
      } else {
        await expect(page.getByRole('alert')).toContainText('Código incorrecto o ya usado');
      }
    }
  });
});
