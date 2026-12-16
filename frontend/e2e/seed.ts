import { createHmac } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, type Page } from '@playwright/test';

const here = dirname(fileURLToPath(import.meta.url));

export interface Seed {
  companies: { mh: string; mjgv: string; cfn: string };
  tokens: { ana: string; beto: string; carla: string; dana: string; eli: string; fer: string; gil: string; hugo: string; iris: string };
}

export function seed(): Seed {
  return JSON.parse(readFileSync(resolve(here, '.seed.json'), 'utf8')) as Seed;
}

export const RFC = { mh: 'MSE150301AB1', mjgv: 'GOVM900215XY9', cfn: 'CFN180710Q42' } as const;

export async function login(page: Page, token: string) {
  await page.goto('/');
  await page.getByText('Entrar con token de desarrollo').click();
  await page.getByLabel('Token').fill(token);
  await page.getByRole('button', { name: 'Entrar' }).click();
}

export async function chooseCompany(page: Page, rfc: string) {
  const select = page.getByTestId('company-selector').locator('select');
  const option = select.locator('option', { hasText: rfc });
  await expect(option).toHaveCount(1);
  await select.selectOption({ value: (await option.getAttribute('value')) ?? '' });
  await expect(page.getByTestId('active-rfc')).toHaveText(`RFC ${rfc}`);
}

/** TOTP (RFC 6238, SHA-1, 6 dígitos) para simular la app autenticadora. */
export function totp(secretB32: string, unixSeconds = Date.now() / 1000): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  let bits = '';
  for (const ch of secretB32.replace(/\s+/g, '')) bits += alphabet.indexOf(ch).toString(2).padStart(5, '0');
  const key = Buffer.from(bits.match(/.{8}/g)?.map((b) => parseInt(b, 2)) ?? []);
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(unixSeconds / 30)));
  const h = createHmac('sha1', key).update(counter).digest();
  const off = (h[h.length - 1] ?? 0) & 0x0f;
  const bin = (h.readUInt32BE(off) & 0x7fffffff) % 1_000_000;
  return bin.toString().padStart(6, '0');
}
