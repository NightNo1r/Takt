import { useT } from '../../lib/i18n';
import { TaskListFilters, useListFilters, filterTasks } from './ListFilters';
import { useCallback, useEffect, useMemo, useState } from 'react';

import { AnimatePresence } from 'framer-motion';

import type { Task, PredefinedStatusId } from '../../../types/models';
import { TERMINAL_STATUSES } from '../../../types/models';

import { selectFocusedTaskId, useAppStore } from '../../stores/appStore';
import { useTaskStore } from '../../stores/taskStore';
import { SectionGroup } from '../tasks/SectionGroup';
import { TaskDetailPage } from '../tasks/TaskDetailPage';
import { TaskList } from '../tasks/TaskList';
import { belongsToToday, deadlineValue, toISODate } from '../tasks/dueDate';
import { TaskSelection } from '../tasks/TaskSelection';

type TodayViewProps = {
  allTasks: Task[];
  error: string | null;
};

export const TodayView = ({
  allTasks,
  error,
}: TodayViewProps) => {
  const t = useT();
  const newTaskTrigger = useAppStore((state) => state.newTaskTrigger);
  const activeView = useAppStore((state) => state.activeView);
  const focusedTaskId = useAppStore(selectFocusedTaskId);
  const setFocusedTaskId = useAppStore((state) => state.setFocusedTaskId);
  const selectedTaskId = useTaskStore((state) => state.selectedTaskId);

  const [filters, setFilters] = useListFilters('today');
  const [now, setNow] = useState(Date.now);
  const day = toISODate(new Date(now));
  useEffect(() => {
    const refresh = () => setNow(Date.now());
    let boundary = new Date(now).setHours(24, 0, 0, 0);
    // Reveal an open task as soon as its planned start passes on a visible board.
    if (filters.started) {
      for (const task of allTasks) {
        const start = deadlineValue(task.plannedDate)?.date.getTime();
        if (start !== undefined && start > now) { boundary = Math.min(boundary, start); }
      }
    }
    const timer = window.setTimeout(refresh, Math.max(1, boundary - Date.now()));
    window.addEventListener('focus', refresh);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('focus', refresh);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [allTasks, filters.started, now]);
  const [isTodayCollapsed, setIsTodayCollapsed] = useState(false);
  const [isDoneCollapsed, setIsDoneCollapsed] = useState(() => !TERMINAL_STATUSES.includes(filters.status as PredefinedStatusId));
  const filtered = Boolean(filters.priority || filters.status || filters.started);
  // Bulk actions can select matching children while checking every child before deletion.
  const candidates = useMemo(() => filterTasks(allTasks, filters), [allTasks, filters]);
  const dragMode = filtered || filters.sort !== 'default' ? 'disabled' : 'local';
  const [focusedIndex, setFocusedIndex] = useState(0);
  // Track the subtask that triggered navigation to parent detail page
  const [navigatedSubtaskId, setNavigatedSubtaskId] = useState<string | null>(null);

  const activeTodayTasks = useMemo(
    () => candidates.filter(
      (task) => !TERMINAL_STATUSES.includes(task.status as PredefinedStatusId) && (filters.started
        ? (deadlineValue(task.plannedDate)?.date.getTime() ?? Infinity) <= now
        : belongsToToday(task, day)),
    ),
    [candidates, day, filters.started, now],
  );
  const doneTodayTasks = useMemo(
    () => filters.started ? [] : candidates.filter(
      (task) => belongsToToday(task, day) && TERMINAL_STATUSES.includes(task.status as PredefinedStatusId),
    ),
    [candidates, day, filters.started],
  );
  useEffect(() => {
    if (!selectedTaskId) {
      return;
    }

    const selectedTask = allTasks.find((task) => task.id === selectedTaskId);
    if (!selectedTask) {
      return;
    }

    if (belongsToToday(selectedTask, day) && TERMINAL_STATUSES.includes(selectedTask.status as PredefinedStatusId)) {
      setIsDoneCollapsed(false);
    } else if (belongsToToday(selectedTask, day) && !TERMINAL_STATUSES.includes(selectedTask.status as PredefinedStatusId)) {
      setIsTodayCollapsed(false);
    }
  }, [allTasks, day, selectedTaskId]);

  const handleOpenDetail = useCallback(
    (taskId: string) => {
      const task = allTasks.find((t) => t.id === taskId);
      if (!task) return;

      // If this is a subtask, navigate to the parent task's detail page
      if (task.parentId) {
        setNavigatedSubtaskId(taskId);
        setFocusedTaskId(task.parentId);
      } else {
        setNavigatedSubtaskId(null);
        setFocusedTaskId(taskId);
      }
    },
    [allTasks, setFocusedTaskId],
  );

  // Clear navigated subtask highlight after animation
  useEffect(() => {
    if (!navigatedSubtaskId) return;
    const timer = setTimeout(() => setNavigatedSubtaskId(null), 1200);
    return () => clearTimeout(timer);
  }, [navigatedSubtaskId]);

  if (focusedTaskId) {
    return (
      <AnimatePresence mode="wait">
        <TaskDetailPage
          key={focusedTaskId}
          taskId={focusedTaskId}
          navigatedSubtaskId={navigatedSubtaskId}
        />
      </AnimatePresence>
    );
  }

  return (
    <div className="h-full overflow-y-auto p-3 pb-14">
      <TaskSelection allTasks={allTasks} subtaskCandidates={filters.started ? activeTodayTasks : filtered ? candidates : allTasks} visibleTasks={[...(isTodayCollapsed ? [] : activeTodayTasks), ...(isDoneCollapsed ? [] : doneTodayTasks)]}>
        {error ? (
          <p className="text-[11px] text-destructive">
            {error}
          </p>
        ) : null}

        <TaskListFilters scope="today" filters={filters} onChange={next => {
          setNow(Date.now());
          setFilters(next);
          if (TERMINAL_STATUSES.includes(next.status as PredefinedStatusId)) { setIsDoneCollapsed(false); }
        }} />
        <SectionGroup
          sectionId="today-active"
          label={filters.started ? t('Already started') : t('Today')}
          count={activeTodayTasks.length}
          isCollapsed={isTodayCollapsed}
          onToggle={() => setIsTodayCollapsed((c) => !c)}
          addTaskConfig={{
            defaultStatus: 'in_progress',
            defaultToday: true,
            showMetadata: true,
            placeholder: t('Add to today...'),
          }}
          triggerAdd={activeView === 'today' ? newTaskTrigger : undefined}
          onRequestFocus={() => setFocusedIndex(0)}
        >
          <TaskList
            dndMode={dragMode}
            tasks={activeTodayTasks}
            allTasks={allTasks}
            emptyMessage={filtered ? t('No tasks match these filters.') : t('Nothing planned for today.')}
            ariaLabel={t('Today tasks')}
            scopeId="today"
            isPrimaryList
            focusedIndex={focusedIndex}
            onFocusedIndexChange={setFocusedIndex}
            onOpenDetail={handleOpenDetail}
          />
        </SectionGroup>

        {!filters.started && <SectionGroup
          sectionId="today-done"
          label={t('Done today')}
          count={doneTodayTasks.length}
          isCollapsed={isDoneCollapsed}
          onToggle={() => setIsDoneCollapsed((c) => !c)}
        >
          <TaskList
            dndMode={dragMode}
            tasks={doneTodayTasks}
            allTasks={allTasks}
            emptyMessage={filtered ? t('No tasks match these filters.') : t('No done tasks today.')}
            ariaLabel={t('Done today tasks')}
            scopeId="today-done"
            onOpenDetail={handleOpenDetail}
          />
        </SectionGroup>}
      </TaskSelection>
    </div>
  );
};
