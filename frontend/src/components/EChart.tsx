import { BarChart, LineChart, ScatterChart } from 'echarts/charts';
import { AriaComponent, GridComponent, LegendComponent, MarkLineComponent, TooltipComponent } from 'echarts/components';
import * as echarts from 'echarts/core';
import { SVGRenderer } from 'echarts/renderers';
import { useEffect, useMemo, useRef } from 'react';
import { useUi, type Theme } from '../stores/ui';

// Solo los módulos usados (tree-shaking): ~1/3 del paquete completo.
echarts.use([BarChart, LineChart, ScatterChart, GridComponent, TooltipComponent, LegendComponent, MarkLineComponent, AriaComponent, SVGRenderer]);

export type EChartsOption = echarts.EChartsCoreOption;

/**
 * Paleta categórica «MH Analytics» (orden fijo, nunca cíclico), validada con
 * scripts/validate_palette.js: oscuro y alto contraste pasan todo sobre sus
 * superficies; en claro tres tonos quedan bajo 3:1, por eso cada gráfica va
 * acompañada de su tabla con los importes (regla de alivio).
 */
const SERIES: Record<Theme, string[]> = {
  light: ['#257de0', '#f47230', '#00b894', '#f2a600'],
  dark: ['#338ced', '#e76624', '#00a888', '#d28e05'],
  contrast: ['#338ced', '#e76624', '#00a888', '#d28e05'],
};

export interface ChartInk {
  series: string[];
  text: string;
  muted: string;
  grid: string;
  surface: string;
}

/** Tintas del tema activo, leídas de las variables CSS del sistema visual. */
export function useChartInk(): ChartInk {
  const theme = useUi((s) => s.theme);
  return useMemo(() => {
    const css = getComputedStyle(document.documentElement);
    const v = (name: string) => css.getPropertyValue(name).trim();
    return { series: SERIES[theme], text: v('--text'), muted: v('--muted'), grid: v('--border'), surface: v('--surface') };
  }, [theme]);
}

export function EChart({ option, height, label }: { option: EChartsOption; height: number; label: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const chart = useRef<echarts.ECharts | null>(null);

  useEffect(() => {
    if (!ref.current) return;
    const c = echarts.init(ref.current, undefined, { renderer: 'svg' });
    chart.current = c;
    const ro = new ResizeObserver(() => c.resize());
    ro.observe(ref.current);
    return () => {
      ro.disconnect();
      c.dispose();
      chart.current = null;
    };
  }, []);

  useEffect(() => {
    chart.current?.setOption({ aria: { enabled: true }, animationDuration: 300, ...option }, { notMerge: true });
  }, [option]);

  return <div ref={ref} role="img" aria-label={label} style={{ width: '100%', height }} />;
}
