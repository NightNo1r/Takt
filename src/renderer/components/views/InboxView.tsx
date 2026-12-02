import { getLocale, useT } from '../../lib/i18n';
import { TaskListFilters, useListFilters, filterTasks } from './ListFilters';
import { useCallback, useMemo, useState } from 'react';

import { AnimatePresence } from 'framer-motion';

import type { ReminderCoverage } from '../../../types/ipc';
import { useReminderCoverage } from '../../stores/reminderStatus';
import { isTerminalStatus, type Task } from '../../../types/models';

import { selectFocusedTaskId, useAppStore } from '../../stores/appStore';
import { SectionGroup } from '../tasks/SectionGroup';
import { TaskDetailPage } from '../tasks/TaskDetailPage';
import { TaskList } from '../tasks/TaskList';
import { TaskSelection, TaskSelectionMark } from '../tasks/TaskSelection';

const coverageLabels: Record<ReminderCoverage['state'], string> = {
  missing: 'Next reminder missing from macOS', permission: 'Notification permission required',
  unknown: 'macOS registration unknown', disabled: 'Notifications disabled in Takt',
  noNext: 'No future signal from current rules', noRule: 'No reminder rule', registered: 'Scheduled in macOS',
};

type InboxViewProps = {
  allTasks: Task[];
  error: string | null;
};

export const InboxView = ({
  allTasks,
  error,
}: InboxViewProps) => {
  const t = useT();
  const newTaskTrigger = useAppStore((state) => state.newTaskTrigger);
  const activeView = useAppStore((state) => state.activeView);
  const focusedTaskId = useAppStore(selectFocusedTaskId);
  const setFocusedTaskId = useAppStore((state) => state.setFocusedTaskId);

  const [isCollapsed, setIsCollapsed] = useState(false);
  const [filters, setFilters] = useListFilters('inbox');
  const scope = filters.inboxScope ?? 'inbox';
  const coverage = useReminderCoverage();
  const needsCoverage = scope === 'withoutNextReminder' || scope === 'coverage';
  const filtered = Boolean(filters.priority || filters.status || scope !== 'inbox');
  // Bulk actions can select matching children while checking every child before deletion.
  const candidates = useMemo(() => filterTasks(allTasks, filters), [allTasks, filters]);
  const dragMode = filtered || filters.sort !== 'default' ? 'disabled' : 'local';
  const [focusedIndex, setFocusedIndex] = useState(0);

  const inboxTasks = useMemo(() => candidates.filter(task => {
    if (scope === 'inbox') { return task.status === 'inbox' && task.parentId === null; }
    if (isTerminalStatus(task.status ?? 'inbox')) { return false; }
    if (needsCoverage) {
      const row = coverage?.get(task.id);
      return !!row && (scope === 'coverage' || row.at === null);
    }
    return true;
  }), [candidates, coverage, scope, needsCoverage]);
  const label = { inbox: 'Inbox', unscheduled: 'Unscheduled', withoutNextReminder: 'Without a next reminder', coverage: 'Reminders after Quit' }[scope];

  const handleOpenDetail = useCallback(
    (taskId: string) => {
      // For subtasks in the list, navigate to the parent task's detail page
      const task = allTasks.find((t) => t.id === taskId);
      if (task?.parentId) {
        setFocusedTaskId(task.parentId);
      } else {
        setFocusedTaskId(taskId);
      }
    },
    [allTasks, setFocusedTaskId],
  );

  if (focusedTaskId) {
    return (
      <AnimatePresence mode="wait">
        <TaskDetailPage key={focusedTaskId} taskId={focusedTaskId} />
      </AnimatePresence>
    );
  }

  return (
    <div className="h-full overflow-y-auto p-3 pb-14">
      <TaskSelection allTasks={allTasks} subtaskCandidates={needsCoverage ? inboxTasks : filtered ? candidates : allTasks} visibleTasks={isCollapsed && scope !== 'coverage' ? [] : inboxTasks}>
        {error ? (
          <p className="text-[11px] text-destructive">
            {error}
          </p>
        ) : null}

        <TaskListFilters scope="inbox" filters={filters} onChange={setFilters} />
        {needsCoverage && !coverage ? <p role="status" className="text-xs text-muted-foreground">
          {coverage === null ? t('Could not read reminder coverage.') : t('Checking reminders…')}
        </p> : scope === 'coverage' ? <section aria-label={t(label)}>
          {Object.entries(coverageLabels).map(([state, heading]) => {
            const matching = inboxTasks.filter(task => coverage?.get(task.id)?.state === state);
            if (!matching.length) { return null; }
            return <div key={state} className="mb-3">
              <h3 className="mb-1 text-xs text-muted-foreground">{t(heading)} · {matching.length}</h3>
              {matching.map(task => {
                const at = coverage!.get(task.id)!.at;
                return <div key={task.id} data-task-row={task.id} className="flex items-center gap-2 border-b border-border/50 py-1 text-sm">
                  <button className="flex-1 text-left" onClick={() => handleOpenDetail(task.id)}>{task.title}</button>
                  {at !== null && <time className="text-xs">{new Date(at * 1000).toLocaleString(getLocale())}</time>}
                  <TaskSelectionMark task={task} />
                </div>;
              })}
            </div>;
          })}
          {!inboxTasks.length && <p className="text-xs">{t('No tasks match these filters.')}</p>}
        </section> : <SectionGroup
          sectionId="inbox"
          label={t(label)}
          count={inboxTasks.length}
          isCollapsed={isCollapsed}
          onToggle={() => setIsCollapsed((c) => !c)}
          addTaskConfig={{
            defaultStatus: 'inbox',
            showMetadata: true,
            placeholder: t('Type to capture...'),
          }}
          triggerAdd={activeView === 'inbox' ? newTaskTrigger : undefined}
          onRequestFocus={() => setFocusedIndex(0)}
        >
          <TaskList
            dndMode={dragMode}
            tasks={inboxTasks}
            allTasks={allTasks}
            emptyMessage={filtered ? t('No tasks match these filters.') : t('Inbox is empty.')}
            ariaLabel={t('Inbox tasks')}
            scopeId="inbox"
            isPrimaryList
            focusedIndex={focusedIndex}
            onFocusedIndexChange={setFocusedIndex}
            onOpenDetail={handleOpenDetail}
          />
        </SectionGroup>}
      </TaskSelection>
    </div>
  );
};
