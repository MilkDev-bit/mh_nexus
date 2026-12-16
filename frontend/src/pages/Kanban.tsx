import {
  DndContext,
  KeyboardSensor,
  PointerSensor,
  useDraggable,
  useDroppable,
  useSensor,
  useSensors,
  type DragEndEvent,
} from '@dnd-kit/core';
import { CSS } from '@dnd-kit/utilities';
import { useState } from 'react';
import { Link } from 'react-router';
import { useCan, useMoveStage, useProjects } from '../api/hooks';
import { errorMessage } from '../api/client';
import type { ProjectRow, Stage } from '../api/schemas';
import { Money } from '../components/Money';

export const STAGE_LABELS: Record<Stage, string> = {
  mh: 'MH',
  wm_activas: 'WM Activas',
  terminadas_mh: 'Obras Terminadas MH',
  terminadas_walmart: 'Obras Terminadas Walmart',
  cancelados: 'Proyectos Cancelados',
};
const STAGES = Object.keys(STAGE_LABELS) as Stage[];

function Card({ p, draggable }: { p: ProjectRow; draggable: boolean }) {
  const { attributes, listeners, setNodeRef, transform, isDragging } = useDraggable({
    id: p.id,
    disabled: !draggable,
  });
  // Sin permiso de mover no se exponen role/aria-disabled de dnd-kit:
  // marcarían como deshabilitado también el enlace a la obra.
  return (
    <article
      ref={setNodeRef}
      className={`kcard${isDragging ? ' dragging' : ''}`}
      style={{ transform: CSS.Translate.toString(transform) }}
      data-testid={`card-${p.name}`}
      {...(draggable ? { ...listeners, ...attributes } : {})}
      aria-roledescription="Tarjeta de obra"
      aria-label={`${p.name}, ${STAGE_LABELS[p.stage]}`}
    >
      <Link to={`/obras/${p.id}`} onPointerDown={(e) => e.stopPropagation()}>
        {p.name}
      </Link>
      <div className="muted small">
        OV {p.sales_order_folio ?? 'sin ligar'} {p.external_obra_id ? `· ${p.external_obra_id}` : ''}
      </div>
      <div className="small">
        Contrato <Money value={p.contract_amount} currency={p.currency_id} />
      </div>
      {p.budget_total !== null && (
        <div className="small">
          Presupuesto <Money value={p.budget_total} />
        </div>
      )}
    </article>
  );
}

function Column({ stage, children, count }: { stage: Stage; children: React.ReactNode; count: number }) {
  const { setNodeRef, isOver } = useDroppable({ id: stage });
  return (
    <section ref={setNodeRef} className={`kcol${isOver ? ' over' : ''}`} aria-label={STAGE_LABELS[stage]} data-testid={`col-${stage}`}>
      <h2>
        {STAGE_LABELS[stage]} <span className="muted">{count}</span>
      </h2>
      {children}
    </section>
  );
}

export function Kanban() {
  const projects = useProjects();
  const can = useCan();
  const move = useMoveStage();
  const [error, setError] = useState<string | null>(null);
  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }), useSensor(KeyboardSensor));

  const onDragEnd = (e: DragEndEvent) => {
    const p = projects.data?.find((x) => x.id === e.active.id);
    const to = e.over?.id as Stage | undefined;
    if (!p || !to || to === p.stage) return;
    setError(null);
    move.mutate({ id: p.id, stage: to, row_version: p.row_version }, { onError: (err) => setError(errorMessage(err)) });
  };

  if (projects.isPending) return <p>Cargando obras…</p>;
  if (projects.isError) return <p role="alert">{errorMessage(projects.error)}</p>;
  return (
    <>
      <h1>Obras</h1>
      {!can.moveKanban && <p className="muted">Solo Operaciones puede mover tarjetas.</p>}
      {error && <p role="alert" className="error">{error}</p>}
      <DndContext sensors={sensors} onDragEnd={onDragEnd}>
        <div className="kanban">
          {STAGES.map((s) => {
            const items = projects.data.filter((p) => p.stage === s);
            return (
              <Column key={s} stage={s} count={items.length}>
                {items.map((p) => (
                  <Card key={p.id} p={p} draggable={can.moveKanban} />
                ))}
              </Column>
            );
          })}
        </div>
      </DndContext>
    </>
  );
}
