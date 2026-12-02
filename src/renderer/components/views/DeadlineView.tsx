import { useT } from '../../lib/i18n';
import { TaskListFilters, useListFilters, filterTasks } from './ListFilters';
import { useEffect, useMemo, useState } from 'react';
import { AnimatePresence } from 'framer-motion';
import { isTerminalStatus, type Task } from '../../../types/models';
import { useAppStore } from '../../stores/appStore';
import { deadlineValue, overdueFrom, toISODate } from '../tasks/dueDate';
import { SectionGroup } from '../tasks/SectionGroup';
import { TaskDetailPage } from '../tasks/TaskDetailPage';
import { TaskList } from '../tasks/TaskList';
import { TaskSelection } from '../tasks/TaskSelection';

// Compare calendar days locally, including timestamps imported with a different UTC offset.
export function upcomingTasks(tasks: Task[], firstDay: string): Task[] {
  return tasks.flatMap(task => {
    if (task.status && isTerminalStatus(task.status)) { return []; }
    const dates = [task.plannedDate, task.dueDate].flatMap(value => {
      const parsed = deadlineValue(value);
      return parsed && toISODate(parsed.date) >= firstDay ? [parsed.date.getTime()] : [];
    });
    if (!dates.length) { return []; }
    return [{ task, time: Math.min(...dates) }];
  }).sort((a, b) => a.time - b.time || a.task.id.localeCompare(b.task.id)).map(item => item.task);
}

type DeadlineTab = 'upcoming' | 'overdue';

// The next local midnight bounds the timer and accounts for calendar or timezone changes.
export function deadlineList(view: DeadlineTab, allTasks: Task[], now: number) {
  const tomorrow = new Date(now);
  let nextRefresh = tomorrow.setHours(24, 0, 0, 0);
  if (view === 'upcoming') {
    const defaultDueDate = toISODate(tomorrow);
    return { tasks: upcomingTasks(allTasks, defaultDueDate), nextRefresh, defaultDueDate };
  }

  const expired: { task: Task; boundary: number }[] = [];
  for (const task of allTasks) {
    if (task.status && isTerminalStatus(task.status)) { continue; }
    const boundary = overdueFrom(task.dueDate);
    if (boundary === undefined) { continue; }
    if (boundary > now) {
      nextRefresh = Math.min(nextRefresh, boundary);
      continue;
    }
    expired.push({ task, boundary });
  }
  expired.sort((a, b) => a.boundary - b.boundary || a.task.id.localeCompare(b.task.id));
  return { tasks: expired.map(row => row.task), nextRefresh, defaultDueDate: undefined };
}

type DeadlineViewProps = { view: DeadlineTab; allTasks: Task[]; error: string | null };

export function DeadlineView({ view, allTasks, error }: DeadlineViewProps) {
  const t = useT();
  const [now, setNow] = useState(Date.now);
  const label = view === 'upcoming' ? t('Upcoming') : t('Overdue');
  const [collapsed, setCollapsed] = useState(false);
  const [filters, setFilters] = useListFilters(view);
  const [subtask, setSubtask] = useState<string | null>(null);
  const focused = useAppStore(state => state.focusedTaskId);
  const setFocused = useAppStore(state => state.setFocusedTaskId);
  const newTask = useAppStore(state => state.newTaskTrigger);
  const { tasks: datedTasks, nextRefresh, defaultDueDate } = useMemo(
    () => deadlineList(view, allTasks, now), [view, allTasks, now],
  );

  const tasks = useMemo(() => filterTasks(datedTasks, filters), [datedTasks, filters]);
  useEffect(() => {
    // Update when a deadline passes, and catch up immediately after sleep or a zone change.
    const refresh = () => setNow(Date.now());
    const timer = window.setTimeout(refresh, Math.max(1, nextRefresh - Date.now()));
    window.addEventListener('focus', refresh);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('focus', refresh);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [nextRefresh, now]);

  if (focused) {
    return <AnimatePresence mode="wait"><TaskDetailPage key={focused} taskId={focused} navigatedSubtaskId={subtask} /></AnimatePresence>;
  }
  return (
    <div className="h-full overflow-y-auto p-3 pb-14">
      <TaskSelection allTasks={allTasks} subtaskCandidates={tasks} visibleTasks={collapsed ? [] : tasks}>
        {error && <p className="text-[11px] text-destructive">{error}</p>}
        <TaskListFilters scope={view} filters={filters} onChange={setFilters} />
        <SectionGroup sectionId={view} label={label} count={tasks.length}
          isCollapsed={collapsed} onToggle={() => setCollapsed(value => !value)}
          triggerAdd={newTask} addTaskConfig={{ defaultStatus: 'active', defaultDueDate, showMetadata: true }}>
          <TaskList tasks={tasks} allTasks={allTasks} scopeId={view} ariaLabel={t('{status} tasks', { status: label })}
            emptyMessage={filters.status || filters.priority ? t('No tasks match these filters.') : view === 'upcoming' ? t('No tasks planned or due after today.') : t('No overdue tasks.')} isPrimaryList dndMode="disabled" onOpenDetail={id => {
              const parent = allTasks.find(task => task.id === id)?.parentId;
              setSubtask(parent ? id : null);
              setFocused(parent ?? id);
            }} />
        </SectionGroup>
      </TaskSelection>
    </div>
  );
}
