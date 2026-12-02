import { useT } from '../../lib/i18n';
import { TaskListFilters, useListFilters, filterTasks } from './ListFilters';
import { useCallback, useMemo, useState } from 'react';

import { AnimatePresence } from 'framer-motion';

import type { Task } from '../../../types/models';

import { selectFocusedTaskId, useAppStore } from '../../stores/appStore';
import { SectionGroup } from '../tasks/SectionGroup';
import { TaskDetailPage } from '../tasks/TaskDetailPage';
import { TaskList } from '../tasks/TaskList';
import { TaskSelection } from '../tasks/TaskSelection';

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
  const filtered = Boolean(filters.priority || filters.status || filters.unscheduled);
  // Bulk actions can select matching children while checking every child before deletion.
  const candidates = useMemo(() => filterTasks(allTasks, filters), [allTasks, filters]);
  const dragMode = filtered || filters.sort !== 'default' ? 'disabled' : 'local';
  const [focusedIndex, setFocusedIndex] = useState(0);

  const inboxTasks = useMemo(
    () =>
      filters.unscheduled ? candidates : candidates.filter(
        (task) =>
          task.status === 'inbox' &&
          task.parentId === null,
      ),
    [candidates, filters.unscheduled],
  );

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
      <TaskSelection allTasks={allTasks} subtaskCandidates={filtered ? candidates : allTasks} visibleTasks={isCollapsed ? [] : inboxTasks}>
        {error ? (
          <p className="text-[11px] text-destructive">
            {error}
          </p>
        ) : null}

        <TaskListFilters scope="inbox" filters={filters} onChange={setFilters} />
        <SectionGroup
          sectionId="inbox"
          label={filters.unscheduled ? t('Unscheduled') : t('Inbox')}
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
        </SectionGroup>
      </TaskSelection>
    </div>
  );
};
