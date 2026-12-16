import { expect, test } from '@playwright/test';
import { chooseCompany, login, RFC, seed } from './seed';

test.describe.configure({ mode: 'serial' });

// CFDI de nómina ficticio (sin sello real), como los que descarga CONTPAQi Nóminas.
function nomina(uuid: string, rfc: string, name: string, curp: string, salary: string): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<cfdi:Comprobante xmlns:cfdi="http://www.sat.gob.mx/cfd/4" xmlns:nomina12="http://www.sat.gob.mx/nomina12" xmlns:tfd="http://www.sat.gob.mx/TimbreFiscalDigital"
  Version="4.0" TipoDeComprobante="N" SubTotal="${salary}" Descuento="0.00" Total="${salary}" Moneda="MXN" Exportacion="01">
  <cfdi:Emisor Rfc="${RFC.mh}" Nombre="EMPRESA FICTICIA" RegimenFiscal="601"/>
  <cfdi:Receptor Rfc="${rfc}" Nombre="${name}" UsoCFDI="CN01"/>
  <cfdi:Complemento>
    <nomina12:Nomina Version="1.2" TipoNomina="O" FechaPago="2026-11-30" FechaInicialPago="2026-11-16" FechaFinalPago="2026-11-30" NumDiasPagados="15" TotalPercepciones="${salary}">
      <nomina12:Receptor Curp="${curp}" NumEmpleado="7" Departamento="Obra"/>
      <nomina12:Percepciones TotalSueldos="${salary}" TotalGravado="${salary}" TotalExento="0.00">
        <nomina12:Percepcion TipoPercepcion="001" Clave="P001" Concepto="Sueldo" ImporteGravado="${salary}" ImporteExento="0.00"/>
      </nomina12:Percepciones>
    </nomina12:Nomina>
    <tfd:TimbreFiscalDigital Version="1.1" UUID="${uuid}"/>
  </cfdi:Complemento>
</cfdi:Comprobante>`;
}

const files = [
  { name: 'juan.xml', mimeType: 'application/xml', buffer: Buffer.from(nomina('7A1B2C3D-4E5F-4061-8273-94A5B6C7D8E9', 'PEGJ900101AB1', 'JUAN PEREZ GARCIA', 'PEGJ900101HNLRRN09', '5000.00')) },
  { name: 'maria.xml', mimeType: 'application/xml', buffer: Buffer.from(nomina('8B2C3D4E-5F60-4172-9384-A5B6C7D8E9F0', 'LOMM920315CD2', 'MARIA LOPEZ MARTINEZ', 'LOMM920315MNLPRR02', '3500.00')) },
  { name: 'otro.txt.xml', mimeType: 'application/xml', buffer: Buffer.from('<no-es-cfdi/>') },
];

test('nómina: RH importa XML y cuadra contra CONTPAQi; Contabilidad genera la póliza sin ver personas', async ({ browser }) => {
  const s = seed();

  // RH
  const rh = await browser.newPage();
  await login(rh, s.tokens.iris);
  await chooseCompany(rh, RFC.mh);
  await rh.getByRole('link', { name: 'Nómina' }).click();
  await rh.getByLabel('Importar XML de nómina').setInputFiles(files);
  await expect(rh.getByText('Listo: 2 de 3 archivos.')).toBeVisible();
  await expect(rh.getByRole('list', { name: 'Resultado de la importación' })).toContainText('no es un CFDI');
  const runs = rh.getByRole('table', { name: 'Nóminas' });
  await expect(runs).toContainText('2026-11-16 al 2026-11-30');
  await expect(runs).toContainText('8,500.00');
  const detail = rh.getByLabel('Detalle de nómina');
  await expect(detail.getByRole('table', { name: 'Recibos de nómina' })).toContainText('MARIA LOPEZ MARTINEZ');
  await detail.getByLabel('Neto total según CONTPAQi (lista de raya)').fill('8500.00');
  await detail.getByRole('button', { name: 'Guardar neto de control' }).click();
  await expect(runs).toContainText('cuadra');
  // RH no ve el panel de póliza.
  await expect(detail.getByRole('form', { name: 'Póliza de nómina' })).toHaveCount(0);

  // Contabilidad
  const ct = await browser.newPage();
  await login(ct, s.tokens.hugo);
  await chooseCompany(ct, RFC.mh);
  await ct.getByRole('link', { name: 'Contabilidad' }).click();
  const base = ct.getByRole('button', { name: 'Cargar catálogo base' });
  await expect(ct.getByRole('heading', { name: 'Contabilidad' })).toBeVisible();
  if (await base.isVisible()) await base.click();
  await expect(ct.getByRole('button', { name: 'Nueva póliza' })).toBeVisible();
  await ct.getByRole('link', { name: 'Nómina' }).click();
  await ct.getByRole('button', { name: '2026-11-16 al 2026-11-30' }).click();
  const d2 = ct.getByLabel('Detalle de nómina');
  await expect(d2.getByRole('table', { name: 'Recibos de nómina' })).toHaveCount(0);
  await expect(d2).not.toContainText('MARIA');
  const f = d2.getByRole('form', { name: 'Póliza de nómina' });
  await f.getByLabel('Cargo: sueldos y salarios').selectOption({ label: '601-84 Otros gastos generales' });
  await f.getByLabel('Abono: neto (banco o por pagar)').selectOption({ label: '201-01 Proveedores nacionales' });
  await f.getByRole('button', { name: 'Generar póliza' }).click();
  await expect(d2).toContainText('Póliza generada (borrador)');
  await ct.screenshot({ path: 'evidencia/nomina.png', fullPage: true });

  // Ventas no ve el menú.
  const v = await browser.newPage();
  await login(v, s.tokens.ana);
  await chooseCompany(v, RFC.mh);
  await expect(v.getByRole('link', { name: 'Obras' })).toBeVisible();
  await expect(v.getByRole('link', { name: 'Nómina' })).toHaveCount(0);
});

test('nómina: RH reparte por obra y la rentabilidad la suma sin mostrar personas', async ({ browser, request }) => {
  test.setTimeout(60_000);
  const s = seed();
  const rh = await browser.newPage();
  await login(rh, s.tokens.iris);
  await chooseCompany(rh, RFC.mh);
  await rh.getByRole('link', { name: 'Nómina' }).click();
  await rh.getByRole('button', { name: '2026-11-16 al 2026-11-30' }).click();
  const detail = rh.getByLabel('Detalle de nómina');
  const rep = detail.getByRole('region', { name: 'Reparto por obra' });
  await expect(rep.getByRole('table', { name: 'Nómina por obra' })).toContainText('8,500.00');
  const obra = rep.getByRole('combobox', { name: 'Obra 1', exact: true });
  const value = await obra.evaluate((el) =>
    Array.from((el as HTMLSelectElement).options).find((o) => o.text.endsWith('Obra MH'))?.value ?? '',
  );
  await obra.selectOption({ value });
  await rep.getByRole('button', { name: 'Repartir nómina' }).click();
  const table = rep.getByRole('table', { name: 'Nómina por obra' });
  await expect(table).toContainText('Obra MH');
  await expect(table.getByRole('row', { name: /Sin repartir/ })).toContainText('0.00');
  await expect(detail.getByRole('table', { name: 'Recibos de nómina' })).toContainText('5,000.00');

  // Rentabilidad: la nómina de noviembre aparece en la obra, sin nombres.
  const v = await browser.newPage();
  await login(v, s.tokens.ana);
  await chooseCompany(v, RFC.mh);
  await v.getByRole('link', { name: 'Rentabilidad' }).click();
  await v.getByTestId('prof-Obra MH').getByRole('link', { name: 'Obra MH' }).click();
  const months = v.getByTestId('months-table');
  await expect(months.getByRole('row', { name: /2026-11/ })).toContainText('8,500.00');
  await expect(v.locator('body')).not.toContainText('MARIA');

  // Limpieza para las demás pruebas de rentabilidad: se quita el reparto.
  const API = `http://127.0.0.1:${process.env.E2E_API_PORT ?? '18081'}`;
  const headers = { authorization: `Bearer ${s.tokens.iris}`, 'x-company-id': s.companies.mh };
  const runs = (await (await request.get(`${API}/api/v1/payroll/runs`, { headers })).json()) as { id: string }[];
  for (const r of runs) {
    const recs = (await (await request.get(`${API}/api/v1/payroll/runs/${r.id}/receipts`, { headers })).json()) as { id: string; status: string }[];
    for (const x of recs.filter((y) => y.status === 'active')) {
      const res = await request.post(`${API}/api/v1/payroll/receipts/${x.id}/allocations`, { headers, data: { splits: [] } });
      expect(res.ok()).toBeTruthy();
    }
  }
});
