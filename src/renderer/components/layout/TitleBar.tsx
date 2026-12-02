import { useT } from '../../lib/i18n';
import { useEffect } from 'react';
import { DndContext, PointerSensor, pointerWithin, useSensor, useSensors } from '@dnd-kit/core';
import { SortableContext, horizontalListSortingStrategy, useSortable } from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import { motion } from 'framer-motion';
import { cn } from '../../lib/utils';
import { navigateToNotes } from '../../lib/notesNavigation';
import { PILL_SLIDE } from '../../lib/animation';
import { type PrimaryView, useAppStore } from '../../stores/appStore';

const TAB_LABELS: Record<PrimaryView, string> = {
  today: 'Today',
  tasks: 'Tasks',
  inbox: 'Inbox',
  notes: 'Notes',
  upcoming: 'Upcoming',
  overdue: 'Overdue',
};

const DRAG_DISTANCE = 5;
const REORDER_HINT = 'Drag to reorder, or focus a tab and press Option + Left or Right.';

function ViewTab({ view, index }: { view: PrimaryView; index: number }) {
  const t = useT();
  const active = useAppStore(state => state.activeView === view);
  const busy = useAppStore(state => state.tabOrderBusy);
  const { setNodeRef, listeners, transform, transition, isDragging } = useSortable({ id: view, disabled: busy });
  return (
    <button
      ref={setNodeRef}
      {...listeners}
      type="button"
      role="tab"
      aria-selected={active}
      aria-current={active ? 'page' : undefined}
      aria-keyshortcuts="Alt+ArrowLeft Alt+ArrowRight"
      title={`${t(TAB_LABELS[view])} (⌘${index + 1}). ${t(REORDER_HINT)}`}
      style={{ transform: CSS.Translate.toString(transform && { ...transform, y: 0 }), transition }}
      className={cn(
        'no-drag relative touch-none select-none rounded-lg px-2.5 py-1 text-[11px] font-medium tracking-[0.01em] outline-none transition-colors focus-visible:ring-1 focus-visible:ring-ring',
        isDragging && 'z-10 cursor-grabbing bg-accent',
        active ? 'text-foreground' : 'text-muted-foreground hover:text-foreground/80',
      )}
      onKeyDown={event => {
        if (!event.altKey || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) { return; }
        event.preventDefault();
        event.stopPropagation();
        void useAppStore.getState().moveTab(view, index + (event.key === 'ArrowLeft' ? -1 : 1));
      }}
      onClick={() => {
        if (view === 'notes') {
          void navigateToNotes({ type: 'default' });
          return;
        }
        useAppStore.getState().setView(view);
      }}
    >
      {active && <motion.span layoutId="nav-pill" className="absolute inset-0 rounded-lg bg-accent"
        transition={PILL_SLIDE} aria-hidden="true" />}
      <span className="relative">{t(TAB_LABELS[view])}</span>
    </button>
  );
}

export const TitleBar = () => {
  const t = useT();
  const order = useAppStore(state => state.tabOrder);
  // A short movement threshold keeps ordinary tab clicks and trackpad taps working.
  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: DRAG_DISTANCE } }));
  useEffect(() => { void useAppStore.getState().loadTabOrder(); }, []);

  return (
    <header data-tauri-drag-region className="drag-region flex h-8 items-center px-2 pt-2">
      <div data-tauri-drag-region aria-hidden className="h-full w-[68px] shrink-0" />
      <div data-tauri-drag-region className="flex-1" />
      <DndContext sensors={sensors} collisionDetection={pointerWithin} onDragEnd={({ active, over }) => {
        if (!over) { return; }
        const view = order.find(tab => tab === active.id);
        if (view) { void useAppStore.getState().moveTab(view, order.findIndex(tab => tab === over.id)); }
      }}>
        <nav className="no-drag flex items-center gap-0.5" aria-label={t('Primary view tabs')} role="tablist">
          <SortableContext items={order} strategy={horizontalListSortingStrategy}>
            {order.map((view, index) => <ViewTab key={view} view={view} index={index} />)}
          </SortableContext>
        </nav>
      </DndContext>
    </header>
  );
};
