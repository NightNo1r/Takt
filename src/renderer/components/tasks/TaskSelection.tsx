import { useT } from '../../lib/i18n';
import { useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react';
import { CheckSquare, Square } from 'lucide-react';
import { isTerminalStatus, type Task, type TaskStatus } from '../../../types/models';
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
  const [pending, setPending] = useState<TaskStatus | 'delete' | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const anchor = useRef<string | null>(null);
  const active = selection !== null;
  const rows = useMemo(() => active ? selectionRows(visibleTasks, subtaskCandidates) : [], [active, visibleTasks, subtaskCandidates]);
  const selected = rows.filter(task => selection?.has(task.id));
  const statusOptions = ['inbox' as const, ...statuses.order].filter(status => statuses.enabled.includes(status));

  // Drop vanished IDs and their confirmation before a sync or filter change can expose stale actions.
  if (selection && selected.length !== selection.size) {
    setSelection(new Set(selected.map(task => task.id)));
    setPending(null);
  }
  if (pending && pending !== 'delete' && !statusOptions.includes(pending)) { setPending(null); }

  function toggle(id: string, range: boolean) {
    const start = rows.findIndex(task => task.id === anchor.current);
    const end = rows.findIndex(task => task.id === id);
    const span = range && start >= 0 && end >= 0
      ? rows.slice(Math.min(start, end), Math.max(start, end) + 1) : null;
    if (!span) { anchor.current = id; }
    // Consecutive clicks can share a render. Apply each toggle to the latest selection.
    setSelection(previous => {
      const next = new Set(previous);
      if (span) {
        for (const task of span) { next.add(task.id); }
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
    if (!(event.metaKey || event.ctrlKey || event.shiftKey) || !(event.target instanceof Element)) { return; }
    if (event.target.closest('button,input,textarea,a,[contenteditable="true"]')) { return; }
    const id = event.target.closest<HTMLElement>('[data-task-row]')?.dataset.taskRow;
    if (!id || id.startsWith('_temp_')) { return; }
    event.preventDefault();
    event.stopPropagation();
    toggle(id, false);
  }

  async function apply() {
    if (!pending || busy || selected.length === 0) { return; }
    setBusy(true);
    setError('');
    try {
      const ids = selected.map(task => task.id);
      await bulkChange(pending === 'delete' ? { ids, delete: true } : { ids, status: pending });
      close();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
      setPending(null);
    } finally {
      setBusy(false);
    }
  }

  if (!active) {
    return (
      <div className={layoutClass} onClickCapture={startFromRow}
        onContextMenuCapture={event => { if (event.ctrlKey) { startFromRow(event); } }}>
        {visibleTasks.length > 0 && (
          <button type="button" className={`self-end ${buttonClass}`}
            title={t('Select tasks (⌘/Ctrl-click a row)')} onClick={() => setSelection(new Set())}>
            {t('Select tasks')}
          </button>
        )}
        {children}
      </div>
    );
  }

  const changing = new Set(selected.filter(task => task.status !== pending).map(task => task.id));
  const otherChildren = allTasks.filter(task => task.parentId && changing.has(task.parentId) && !selection.has(task.id));
  const openChildren = otherChildren.filter(task => !isTerminalStatus(task.status ?? 'active'));
  const blocked = (pending === 'delete' || pending === 'done') && openChildren.length > 0;
  const count = t(selected.length === 1 ? '{count} task' : '{count} tasks', { count: selected.length });

  return (
    <div className={layoutClass} onKeyDown={event => {
      if (event.key === 'Escape' && !busy) {
        event.stopPropagation();
        if (pending) { setPending(null); } else { close(); }
      }
    }}>
      <fieldset disabled={busy} aria-busy={busy}>
        <div className="sticky top-0 z-10 space-y-2 bg-background pb-2">
          <div className="flex flex-wrap items-center gap-2">
            <span className="mr-auto text-[13px]" role="status">{t('{count} selected', { count: selected.length })}</span>
            {pending ? (
              <>
                <button type="button" className={buttonClass} onClick={() => setPending(null)}>{t('Back')}</button>
                <button type="button" className={buttonClass} disabled={blocked} onClick={() => void apply()}>
                  {pending === 'delete' ? t('Confirm deletion') : t('Confirm move')}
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
                <button type="button" className={buttonClass} disabled={!selected.length}
                  onClick={() => setPending('delete')}>{t('Delete')}</button>
                <button type="button" className={buttonClass} onClick={close}>{t('Cancel')}</button>
              </>
            )}
          </div>
          {pending && (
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
        </div>
        <div role="group" aria-label={t('Select tasks')} className="divide-y divide-border/40 rounded-md border border-border/60">
          {rows.map(task => {
            const checked = selection.has(task.id);
            const Icon = checked ? CheckSquare : Square;
            return (
              <button key={task.id} type="button" role="checkbox" aria-checked={checked}
                aria-label={task.title} onClick={event => toggle(task.id, event.shiftKey)}
                className={`flex min-h-10 w-full items-center gap-2 px-2 text-left text-[13px] hover:bg-accent/40 aria-checked:bg-accent ${task.parentId ? 'pl-6' : ''}`}>
                <Icon className="size-4 shrink-0" aria-hidden="true" />
                <span className="min-w-0 flex-1 break-words">{task.title}</span>
                <span className="text-[11px] text-muted-foreground">{selectStatusLabel(task.status ?? 'active')}</span>
              </button>
            );
          })}
        </div>
      </fieldset>
    </div>
  );
}
