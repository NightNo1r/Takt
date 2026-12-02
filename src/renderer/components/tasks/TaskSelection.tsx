import { useT } from '../../lib/i18n';
import { createContext, useContext, useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react';
import { ReminderRulesEditor } from '../ReminderRulesEditor';
import { isTerminalStatus, type ReminderRule, type Task, type TaskStatus } from '../../../types/models';
import { useTaskStore } from '../../stores/taskStore';
import { selectStatusLabel, useTaskStatusConfigStore } from '../../stores/taskStatusConfigStore';

type Props = {
  visibleTasks: Task[];
  allTasks: Task[];
  subtaskCandidates?: Task[];
  children: ReactNode;
};

const layoutClass = 'mx-auto flex w-full max-w-3xl flex-col gap-3';
const buttonClass = 'rounded border border-border px-2 py-1 text-[12px] hover:bg-accent disabled:opacity-40';

const SelectionContext = createContext<{
  selected: Set<string>;
  eligible: Set<string>;
  busy: boolean;
  toggle: (id: string, range: boolean) => void;
} | null>(null);

export const useTaskSelection = () => useContext(SelectionContext);

// The same trailing slot shows a filled circle in every occurrence of a selected task.
export function TaskSelectionMark({ task }: { task: Task }) {
  const mode = useTaskSelection();
  if (!mode?.eligible.has(task.id)) { return null; }
  return <button type="button" role="checkbox" aria-label={task.title} aria-checked={mode.selected.has(task.id)}
    data-select-id={task.id} disabled={mode.busy} onClick={event => {
      event.stopPropagation();
      mode.toggle(task.id, event.shiftKey);
    }} className="group/mark inline-flex size-6 shrink-0 items-center justify-center rounded-full focus-visible:ring-1 focus-visible:ring-ring">
    <span aria-hidden="true" className="size-4 rounded-full border border-muted-foreground group-aria-checked/mark:border-foreground group-aria-checked/mark:bg-foreground" />
  </button>;
}

// Expose each subtask beside its parent so a group action can include it by explicit selection.
function selectionRows(visibleTasks: Task[], allTasks: Task[]) {
  const visible = new Set(visibleTasks.map(task => task.id));
  const children = new Map<string, Task[]>();
  for (const task of allTasks) {
    if (!task.parentId) { continue; }
    const siblings = children.get(task.parentId);
    if (siblings) { siblings.push(task); } else { children.set(task.parentId, [task]); }
  }

  const stack = visibleTasks.filter(task => !task.parentId || !visible.has(task.parentId)).reverse();
  const seen = new Set<string>();
  const ordered: Task[] = [];
  while (stack.length > 0) {
    const task = stack.pop()!;
    if (seen.has(task.id) || task.id.startsWith('_temp_')) { continue; }
    seen.add(task.id);
    ordered.push(task);
    const subtasks = children.get(task.id) ?? [];
    for (let i = subtasks.length - 1; i >= 0; i--) { stack.push(subtasks[i]); }
  }
  return ordered;
}

export function TaskSelection({ visibleTasks, allTasks, subtaskCandidates = allTasks, children }: Props) {
  const t = useT();
  const bulkChange = useTaskStore(state => state.bulkChange);
  const statuses = useTaskStatusConfigStore(state => state.config);
  const [selection, setSelection] = useState<Set<string> | null>(null);
  const [pending, setPending] = useState<TaskStatus | 'delete' | 'remind' | null>(null);
  const [rules, setRules] = useState<ReminderRule[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const anchor = useRef<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const active = selection !== null;
  const rows = useMemo(() => active ? selectionRows(visibleTasks, subtaskCandidates) : [], [active, visibleTasks, subtaskCandidates]);
  const eligible = useMemo(() => new Set(rows.map(task => task.id)), [rows]);
  const selected = rows.filter(task => selection?.has(task.id));
  const statusOptions = ['inbox' as const, ...statuses.order].filter(status => statuses.enabled.includes(status));

  // Drop vanished IDs and their confirmation before a sync or filter change can expose stale actions.
  if (selection && selected.length !== selection.size) {
    setSelection(new Set(selected.map(task => task.id)));
    setPending(null);
  }
  if (pending && pending !== 'delete' && pending !== 'remind' && !statusOptions.includes(pending)) { setPending(null); }

  function toggle(id: string, range: boolean) {
    if (busy) { return; }
    // Range selection follows the rendered order, including only expanded subtasks.
    const order = range ? Array.from(list.current?.querySelectorAll<HTMLElement>('[data-select-id]') ?? [],
      node => node.dataset.selectId!) : [];
    const start = anchor.current ? order.indexOf(anchor.current) : -1;
    const end = order.indexOf(id);
    const span = start >= 0 && end >= 0 ? order.slice(Math.min(start, end), Math.max(start, end) + 1) : null;
    if (!span) { anchor.current = id; }
    // Consecutive clicks can share a render. Apply each toggle to the latest selection.
    setSelection(previous => {
      const next = new Set(previous);
      if (span) {
        for (const member of span) { next.add(member); }
      } else if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
    setPending(null);
    setError('');
  }

  function close() {
    anchor.current = null;
    setSelection(null);
    setPending(null);
    setError('');
  }

  function startFromRow(event: MouseEvent) {
    if (!(event.target instanceof Element)) { return; }
    if (!active && !(event.metaKey || event.ctrlKey || event.shiftKey)) { return; }
    if (event.target.closest('button,input,textarea,a,[contenteditable="true"]')) { return; }
    const id = event.target.closest<HTMLElement>('[data-task-row]')?.dataset.taskRow;
    if (!id || id.startsWith('_temp_')) { return; }
    event.preventDefault();
    event.stopPropagation();
    if (!active || eligible.has(id)) { toggle(id, event.shiftKey); }
  }

  async function apply() {
    if (!pending || busy || selected.length === 0) { return; }
    setBusy(true);
    setError('');
    try {
      const ids = selected.map(task => task.id);
      if (pending === 'remind') {
        await bulkChange({ ids, addReminderRules: rules });
      } else {
        await bulkChange(pending === 'delete' ? { ids, delete: true } : { ids, status: pending });
      }
      close();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
      setPending(null);
    } finally {
      setBusy(false);
    }
  }

  const changing = new Set(selected.filter(task => task.status !== pending).map(task => task.id));
  const otherChildren = allTasks.filter(task => task.parentId && changing.has(task.parentId) && !selection?.has(task.id));
  const openChildren = otherChildren.filter(task => !isTerminalStatus(task.status ?? 'active'));
  const openSelection = selected.length > 0 && selected.every(task => !isTerminalStatus(task.status ?? 'inbox'));
  const blocked = pending === 'remind' ? !openSelection || !rules.length : (pending === 'delete' || pending === 'done') && openChildren.length > 0;
  const count = t(selected.length === 1 ? '{count} task' : '{count} tasks', { count: selected.length });

  return (
    <SelectionContext.Provider value={selection ? { selected: selection, eligible, busy, toggle } : null}>
      <div ref={list} className={layoutClass} onClickCapture={startFromRow}
        onContextMenuCapture={event => { if (!active && event.ctrlKey) { startFromRow(event); } }}
        onKeyDownCapture={event => {
          if (active && event.key === 'Escape' && !busy) {
            event.preventDefault();
            event.stopPropagation();
            if (pending) { setPending(null); } else { close(); }
          }
        }}>
        {(active || visibleTasks.length > 0) && <div className="sticky top-0 z-10 min-h-8 bg-background">
          {active ? <fieldset disabled={busy} aria-busy={busy} className="bg-background">
            <div className="flex flex-wrap items-center gap-2">
              <span className="mr-auto text-[13px]" role="status">{t('{count} selected', { count: selected.length })}</span>
              {pending ? (
                <>
                  <button type="button" className={buttonClass} onClick={() => setPending(null)}>{t('Back')}</button>
                  <button type="button" className={buttonClass} disabled={blocked} onClick={() => void apply()}>
                    {pending === 'remind' ? t('Apply reminders') : pending === 'delete' ? t('Confirm deletion') : t('Confirm move')}
                  </button>
                </>
              ) : (
                <>
                  <select aria-label={t('Move selected tasks to status')} className={buttonClass} value=""
                    disabled={!selected.length} onChange={event => setPending(event.target.value as TaskStatus)}>
                    <option value="" disabled>{t('Move to…')}</option>
                    {statusOptions.map(status => (
                      <option key={status} value={status} disabled={selected.every(task => task.status === status)}>
                        {selectStatusLabel(status)}
                      </option>
                    ))}
                  </select>
                  <button type="button" className={buttonClass} disabled={!openSelection}
                    onClick={() => { setRules([]); setPending('remind'); }}>{t('Add reminders')}</button>
                  <button type="button" className={buttonClass} disabled={!selected.length}
                    onClick={() => setPending('delete')}>{t('Delete')}</button>
                  <button type="button" className={buttonClass} onClick={close}>{t('Cancel')}</button>
                </>
              )}
            </div>
            {pending === 'remind' && <ReminderRulesEditor expanded rules={rules} onChange={setRules}
              hasDue={selected.every(task => !!task.dueDate)} hasPlan={selected.every(task => !!task.plannedDate)} />}
            {pending && pending !== 'remind' && (
              <p className="text-[12px]" role="status">
                {pending === 'delete' ? t('Delete {count}?', { count }) : t('Move {count} to {status}?', { count, status: selectStatusLabel(pending) })}{' '}
                {pending === 'delete' && selected.some(t => t.recurrence && !isTerminalStatus(t.status ?? 'inbox'))
                  && t('Deleting open occurrences stops their series.') + ' '}
                {blocked ? (subtaskCandidates === allTasks ? t('Select the remaining open subtasks first.') : t('Include the remaining open subtasks from the Tasks view first.'))
                  : otherChildren.length > 0 && (pending === 'delete'
                    ? t('Unselected subtasks will become separate tasks.') : t('Unselected subtasks will keep their status.'))}
              </p>
            )}
            {error && <p className="text-[12px] text-destructive" role="alert">{t(error)}</p>}
          </fieldset> : <button type="button" className={`float-right ${buttonClass}`}
            title={t('Select tasks (⌘/Ctrl-click a row)')} onClick={() => setSelection(new Set())}>
            {t('Select tasks')}
          </button>}
        </div>}
        {children}
      </div>
    </SelectionContext.Provider>
  );
}
