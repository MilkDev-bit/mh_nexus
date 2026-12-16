import { useMemo } from 'react';
import { Link, useParams } from 'react-router';
import { errorMessage } from '../api/client';
import { useCan, useProfitability, useProfitabilityDetail, useProjects } from '../api/hooks';
import type { ProfitabilityDetail, ProjectProfitability } from '../api/schemas';
import { EChart, useChartInk, type ChartInk, type EChartsOption } from '../components/EChart';
import { CATEGORY_LABELS, Expenses } from '../components/Expenses';
import { Money } from '../components/Money';
import { Tile } from '../components/Tile';
import { formatAmount, isNegative } from '../lib/decimal';

const ALERTS: Record<string, string> = {
  margen_negativo: 'Margen negativo',
  margen_proyectado_negativo: 'Margen proyectado negativo',
  costo_sobre_presupuesto: 'Costo proyectado sobre presupuesto',
  sin_presupuesto: 'Sin presupuesto',
  sin_contrato: 'Sin monto de contrato',
  oc_en_otra_moneda_excluida: 'OC en otra moneda excluida',
  facturado_sobre_contrato: 'Facturado sobre contrato',
};

const BUCKET_LABELS: Record<string, string> = { compras: 'Compras recibidas', almacen: 'Salidas de almacén', nomina: 'Nómina (CONTPAQi)', ...CATEGORY_LABELS };

// Solo para la geometría de la gráfica; las cifras que se leen salen de las cadenas exactas.
const n = (s: string) => Number(s);
const pctText = (p: string | null) => (p === null ? '—' : `${p} %`);


function axisCommon(ink: ChartInk) {
  return {
    axisLine: { lineStyle: { color: ink.grid } },
    axisLabel: { color: ink.muted },
    splitLine: { lineStyle: { color: ink.grid, opacity: 0.5 } },
  };
}

const money = (v: number) => formatAmount(v.toFixed(2));

/** Tope de eje "redondo" (1-2-5) que deja ver la línea de contrato. */
function niceCeil(x: number): number {
  if (x <= 0) return 1;
  const p = 10 ** Math.floor(Math.log10(x));
  const f = x / p;
  const step = f <= 1 ? 1 : f <= 2 ? 2 : f <= 2.5 ? 2.5 : f <= 5 ? 5 : 10;
  return step * p;
}

/** Costo por obra: compras + almacén + gastos (real) y comprometido (textura), contra el contrato. */
function costByProjectOption(rows: ProjectProfitability[], ink: ChartInk): EChartsOption {
  const names = rows.map((r) => r.name);
  const seg = (key: 'compras' | 'almacen' | 'gastos' | 'comprometido', name: string, i: number, decal = false) => ({
    name,
    type: 'bar',
    stack: 'costo',
    barMaxWidth: 22,
    itemStyle: {
      color: ink.series[i],
      borderColor: ink.surface,
      borderWidth: 2,
      borderRadius: 4,
      ...(decal ? { decal: { symbol: 'rect', dashArrayX: [1, 0], dashArrayY: [3, 3], rotation: Math.PI / 4, color: 'rgba(0,0,0,0.25)' } } : {}),
    },
    emphasis: { focus: 'series' },
    data: rows.map((r) => n(r[key])),
  });
  return {
    grid: { left: 8, right: 24, top: 40, bottom: 8, containLabel: true },
    legend: { top: 0, left: 0, textStyle: { color: ink.text }, itemWidth: 12, itemHeight: 12 },
    tooltip: {
      trigger: 'axis',
      axisPointer: { type: 'shadow' },
      formatter: (params: unknown) => {
        const p = (params as { dataIndex: number }[])[0];
        const r = p ? rows[p.dataIndex] : undefined;
        if (!r) return '';
        const line = (l: string, v: string) => `${l}: <b>${formatAmount(v)}</b>`;
        return [
          `<b>${r.name}</b>`,
          line('Contrato', r.contrato_mxn),
          line('Compras recibidas', r.compras),
          line('Salidas de almacén', r.almacen),
          line('Gastos y nómina', r.gastos),
          line('Costo real', r.costo_real),
          line('Comprometido', r.comprometido),
          `Margen: <b>${formatAmount(r.margen)}</b> (${pctText(r.margen_pct)})`,
        ].join('<br/>');
      },
    },
    xAxis: { type: 'value', ...axisCommon(ink), axisLabel: { color: ink.muted, formatter: money } },
    yAxis: { type: 'category', data: names, inverse: true, ...axisCommon(ink), axisLabel: { color: ink.text } },
    series: [
      seg('compras', 'Compras recibidas', 0),
      seg('almacen', 'Salidas de almacén', 1),
      seg('gastos', 'Gastos y nómina', 2),
      seg('comprometido', 'Comprometido (por recibir)', 3, true),
      {
        name: 'Contrato',
        type: 'scatter',
        symbol: 'diamond',
        symbolSize: 12,
        itemStyle: { color: ink.text, borderColor: ink.surface, borderWidth: 2 },
        data: rows.map((r) => n(r.contrato_mxn)),
        z: 5,
      },
    ],
  };
}

export function ProfitabilityList() {
  const can = useCan();
  const q = useProfitability(can.loaded && can.seeProfitability);
  const ink = useChartInk();
  const option = useMemo(() => (q.data ? costByProjectOption(q.data.projects, ink) : null), [q.data, ink]);

  if (!can.loaded) return <p>Cargando…</p>;
  if (!can.seeProfitability) {
    return <p role="alert">La rentabilidad solo la ven administradores o quien tiene el permiso de ver rentabilidad en esta razón social.</p>;
  }
  if (q.isPending) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const s = q.data.summary;
  return (
    <>
      <h1>Rentabilidad por obra</h1>
      <p className="muted small">
        Costo real = compras recibidas + salidas de almacén + gastos de obra registrados en Nexus. Lo comprometido aún no es costo.
        Importes en MXN.
      </p>
      <div className="tiles">
        <Tile label="Contrato" value={formatAmount(s.contrato_mxn)} sub={`${s.obras} obras`} testId="tile-contrato" />
        <Tile label="Costo real" value={formatAmount(s.costo_real)} testId="tile-costo" />
        <Tile label="Comprometido" value={formatAmount(s.comprometido)} sub="OC aprobadas por recibir" />
        <Tile label="Margen" value={formatAmount(s.margen)} sub={pctText(s.margen_pct)} testId="tile-margen" negative={isNegative(s.margen)} />
        <Tile label="Obras con margen negativo" value={String(s.obras_con_margen_negativo)} negative={s.obras_con_margen_negativo > 0} />
      </div>
      <div className="tiles">
        <Tile label="Facturado (sin IVA)" value={formatAmount(s.facturado)} sub="CFDI timbrados vigentes" testId="tile-facturado" />
        <Tile label="Cobrado (sin IVA)" value={formatAmount(s.cobrado)} testId="tile-cobrado" />
        <Tile label="Por cobrar (con IVA)" value={formatAmount(s.por_cobrar)} testId="tile-por-cobrar" />
      </div>
      {option && q.data.projects.length > 0 && (
        <div className="chart-card">
          <h2>Costo por obra contra contrato</h2>
          <EChart option={option} height={Math.max(180, 60 + q.data.projects.length * 44)} label="Costo por obra: compras, almacén, gastos y comprometido, comparado con el contrato. Los importes exactos están en la tabla." />
        </div>
      )}
      <div className="table-wrap">
        <table data-testid="profitability-table">
          <thead>
            <tr>
              <th scope="col">Obra</th><th scope="col">OV</th>
              <th scope="col" className="num">Contrato</th><th scope="col" className="num">Presupuesto</th>
              <th scope="col" className="num">Costo real</th><th scope="col" className="num">Comprometido</th>
              <th scope="col" className="num">Margen</th><th scope="col" className="num">Margen %</th>
              <th scope="col" className="num">Facturado</th><th scope="col" className="num">Cobrado</th>
              <th scope="col">Alertas</th>
            </tr>
          </thead>
          <tbody>
            {q.data.projects.map((p) => (
              <tr key={p.project_id} data-testid={`prof-${p.name}`}>
                <td><Link to={`/rentabilidad/${p.project_id}`}>{p.name}</Link></td>
                <td>{p.sales_order_folio ?? '—'}</td>
                <td className="num"><Money value={p.contrato_mxn} /></td>
                <td className="num"><Money value={p.presupuesto} /></td>
                <td className="num"><Money value={p.costo_real} /></td>
                <td className="num"><Money value={p.comprometido} /></td>
                <td className="num"><Money value={p.margen} /></td>
                <td className={`num${p.margen_pct && isNegative(p.margen_pct) ? ' negative' : ''}`}>{pctText(p.margen_pct)}</td>
                <td className="num"><Money value={p.facturado} /></td>
                <td className="num"><Money value={p.cobrado} /></td>
                <td>{p.alertas.map((a) => <span key={a} className="tag warn">{ALERTS[a] ?? a}</span>)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

function cumulativeOption(d: ProfitabilityDetail, ink: ChartInk): EChartsOption {
  // Etiquetas de referencia en extremos opuestos para no chocar con el último punto.
  const ref = (name: string, value: string, type: 'dashed' | 'dotted', position: 'insideEndTop' | 'insideStartTop') => ({
    name,
    yAxis: n(value),
    lineStyle: { color: ink.muted, type, width: 1.5 },
    label: { color: ink.muted, formatter: `${name}: ${formatAmount(value)}`, position },
  });
  const lines = [ref('Contrato', d.contrato_mxn, 'dashed', 'insideEndTop')];
  if (n(d.presupuesto) > 0) lines.push(ref('Presupuesto', d.presupuesto, 'dotted', 'insideStartTop'));
  return {
    grid: { left: 8, right: 24, top: 24, bottom: 8, containLabel: true },
    tooltip: {
      trigger: 'axis',
      formatter: (params: unknown) => {
        const p = (params as { dataIndex: number }[])[0];
        const m = p ? d.por_mes[p.dataIndex - 1] : undefined;
        if (!m) return 'Inicio: <b>0.00</b>';
        return [
          `<b>${m.mes}</b>`,
          `Compras: ${formatAmount(m.compras)}`,
          `Almacén: ${formatAmount(m.almacen)}`,
          `Gastos: ${formatAmount(m.gastos)}`,
          `Acumulado: <b>${formatAmount(m.acumulado)}</b>`,
        ].join('<br/>');
      },
    },
    // El acumulado arranca en 0 ("Inicio") para que una obra con un solo mes ya muestre trazo.
    xAxis: { type: 'category', data: ['Inicio', ...d.por_mes.map((m) => m.mes)], boundaryGap: false, ...axisCommon(ink) },
    yAxis: {
      type: 'value',
      ...axisCommon(ink),
      axisLabel: { color: ink.muted, formatter: money },
      max: (v: { max: number }) => niceCeil(Math.max(v.max, n(d.contrato_mxn), n(d.presupuesto)) * 1.05),
    },
    series: [
      {
        name: 'Costo acumulado',
        type: 'line',
        data: [0, ...d.por_mes.map((m) => n(m.acumulado))],
        showSymbol: true,
        label: {
          show: true,
          position: 'top',
          color: ink.text,
          formatter: (p: { dataIndex: number }) => (p.dataIndex === d.por_mes.length ? formatAmount(d.por_mes[p.dataIndex - 1]?.acumulado ?? '0') : ''),
        },
        lineStyle: { width: 2, color: ink.series[0] },
        itemStyle: { color: ink.series[0], borderColor: ink.surface, borderWidth: 2 },
        symbol: 'circle',
        symbolSize: 8,
        markLine: { symbol: 'none', silent: true, data: lines },
      },
    ],
  };
}

function categoryOption(d: ProfitabilityDetail, ink: ChartInk): EChartsOption {
  const rows = d.por_categoria;
  return {
    grid: { left: 8, right: 90, top: 8, bottom: 8, containLabel: true },
    tooltip: {
      trigger: 'item',
      formatter: (p: unknown) => {
        const r = rows[(p as { dataIndex: number }).dataIndex];
        return r ? `${BUCKET_LABELS[r.bucket] ?? r.bucket}: <b>${formatAmount(r.monto)}</b>` : '';
      },
    },
    xAxis: { type: 'value', ...axisCommon(ink), axisLabel: { show: false }, splitLine: { show: false } },
    yAxis: { type: 'category', inverse: true, data: rows.map((r) => BUCKET_LABELS[r.bucket] ?? r.bucket), ...axisCommon(ink), axisLabel: { color: ink.text } },
    series: [
      {
        name: 'Costo',
        type: 'bar',
        barMaxWidth: 18,
        data: rows.map((r) => n(r.monto)),
        itemStyle: { color: ink.series[0], borderRadius: [0, 4, 4, 0] },
        label: { show: true, position: 'right', color: ink.text, formatter: (p: { dataIndex: number }) => formatAmount(rows[p.dataIndex]?.monto ?? '0') },
      },
    ],
  };
}

export function ProfitabilityProject() {
  const { id = '' } = useParams();
  const can = useCan();
  const q = useProfitabilityDetail(id, can.loaded && can.seeProfitability);
  const ink = useChartInk();
  const options = useMemo(() => (q.data ? { cum: cumulativeOption(q.data, ink), cat: categoryOption(q.data, ink) } : null), [q.data, ink]);

  if (!can.loaded) return <p>Cargando…</p>;
  if (!can.seeProfitability) return <p role="alert">No tienes permiso para ver rentabilidad en esta razón social.</p>;
  if (q.isPending) return <p>Cargando…</p>;
  if (q.isError) return <p role="alert">{errorMessage(q.error)}</p>;
  const d = q.data;
  return (
    <>
      <p><Link to="/rentabilidad">← Rentabilidad</Link> · <Link to={`/obras/${d.project_id}`}>Explosión de Insumos</Link></p>
      <h1>{d.name} · Rentabilidad</h1>
      {d.currency_id !== 'MXN' && <p className="muted small">Contrato en {d.currency_id}, convertido a MXN con tipo de cambio {d.fx_rate}.</p>}
      {d.alertas.length > 0 && (
        <p>{d.alertas.map((a) => <span key={a} className="tag warn">{ALERTS[a] ?? a}</span>)}</p>
      )}
      <div className="tiles">
        <Tile label="Contrato" value={formatAmount(d.contrato_mxn)} sub={d.sales_order_folio ? `OV ${d.sales_order_folio}` : undefined} />
        <Tile label="Costo real" value={formatAmount(d.costo_real)} sub={d.ejercido_pct ? `${d.ejercido_pct} % del presupuesto` : 'sin presupuesto'} testId="detail-costo" />
        <Tile label="Margen" value={formatAmount(d.margen)} sub={pctText(d.margen_pct)} negative={isNegative(d.margen)} testId="detail-margen" />
        <Tile label="Margen proyectado" value={formatAmount(d.margen_proyectado)} sub={`con ${formatAmount(d.comprometido)} comprometido`} negative={isNegative(d.margen_proyectado)} />
      </div>
      <div className="tiles">
        <Tile label="Facturado (sin IVA)" value={formatAmount(d.facturado)} sub={`por facturar ${formatAmount(d.por_facturar)}`} testId="detail-facturado" />
        <Tile label="Cobrado (sin IVA)" value={formatAmount(d.cobrado)} sub={`por cobrar ${formatAmount(d.por_cobrar)} con IVA`} testId="detail-cobrado" />
        <Tile label="Flujo de la obra" value={formatAmount(d.flujo)} sub="cobrado − costo real" negative={isNegative(d.flujo)} testId="detail-flujo" />
      </div>
      {options && d.por_mes.length > 0 ? (
        <div className="charts-2">
          <div className="chart-card">
            <h2>Costo acumulado por mes</h2>
            <EChart option={options.cum} height={260} label="Costo acumulado por mes contra contrato y presupuesto. Detalle en la tabla de meses." />
          </div>
          <div className="chart-card">
            <h2>Costo por concepto</h2>
            <EChart option={options.cat} height={Math.max(160, 40 + d.por_categoria.length * 36)} label="Costo real por concepto." />
          </div>
        </div>
      ) : (
        <p className="muted">Aún no hay costos registrados en esta obra.</p>
      )}
      {d.por_mes.length > 0 && (
        <div className="table-wrap">
          <table data-testid="months-table">
            <thead>
              <tr>
                <th scope="col">Mes</th><th scope="col" className="num">Compras</th><th scope="col" className="num">Almacén</th>
                <th scope="col" className="num">Gastos y nómina</th><th scope="col" className="num">Acumulado</th>
              </tr>
            </thead>
            <tbody>
              {d.por_mes.map((m) => (
                <tr key={m.mes}>
                  <td>{m.mes}</td>
                  <td className="num"><Money value={m.compras} /></td>
                  <td className="num"><Money value={m.almacen} /></td>
                  <td className="num"><Money value={m.gastos} /></td>
                  <td className="num"><Money value={m.acumulado} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <Expenses projectId={d.project_id} />
    </>
  );
}

/** Gastos de obra para Compras/Pagos (sin acceso a márgenes). */
export function ProjectExpensesPage() {
  const { id = '' } = useParams();
  const project = useProjects().data?.find((p) => p.id === id);
  return (
    <>
      <p><Link to={`/obras/${id}`}>← Explosión de Insumos</Link></p>
      <h1>{project?.name ?? 'Obra'} · Gastos de obra</h1>
      <Expenses projectId={id} />
    </>
  );
}
