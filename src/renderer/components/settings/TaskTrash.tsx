import { t, getLocale } from '../../lib/i18n';
import { useEffect, useState } from 'react';
import type { TrashTask } from '../../../types/ipc';
import { getUntask } from '../../lib/untask';
import { SettingsSection } from './SettingsSection';

const BUTTON = 'rounded border border-border px-2 py-1 text-xs disabled:opacity-50';

export function TaskTrash() {
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<TrashTask[] | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [refresh, setRefresh] = useState(0);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) { return; }
    return getUntask().tasks.onTaskDataChanged(() => setRefresh(count => count + 1));
  }, [open]);

  useEffect(() => {
    if (!open) { return; }
    let current = true;
    // Keep selections on refresh only while the items still exist in Trash.
    getUntask().tasks.trash().then(next => {
      if (!current) { return; }
      setRows(next);
      setSelected(ids => ids.filter(id => next.some(task => task.id === id)));
    }).catch(reason => { if (current) { setError(String(reason)); } });
    return () => { current = false; };
  }, [open, refresh]);

  async function restore() {
    setSaving(true);
    setError('');
    try {
      await getUntask().tasks.restore(selected);
      setSelected([]);
      setRefresh(count => count + 1);
    } catch (reason) { setError(String(reason)); }
    finally { setSaving(false); }
  }

  const byId = new Map(rows?.map(task => [task.id, task]));
  const standalone = rows?.some(task => selected.includes(task.id) && task.parentId &&
    byId.has(task.parentId) && !selected.includes(task.parentId));

  return <SettingsSection title={t('Trash')}>
    <div className="space-y-2 p-2 text-xs">
      <button type="button" className={BUTTON} aria-expanded={open} onClick={() => {
        setOpen(!open); setRows(null); setSelected([]); setError('');
      }}>{open ? t('Close Trash') : t('Open Trash')}</button>
      {open && rows && (rows.length ? <>
        <ul className="max-h-64 space-y-1 overflow-y-auto">{rows.map(task => <li key={task.id}>
          <label className="flex items-center gap-2">
            <input type="checkbox" disabled={saving} checked={selected.includes(task.id)}
              onChange={event => {
                const checked = event.target.checked;
                setSelected(ids => checked ? [...ids, task.id] : ids.filter(id => id !== task.id));
              }} />
            <span className="flex-1">{task.title}
              {task.parentId && byId.has(task.parentId) &&
                <small className="block text-muted-foreground">{t('Parent in Trash ·')} {byId.get(task.parentId)?.title}</small>}
            </span>
            <time className="text-muted-foreground" dateTime={task.deletedAt}>{new Date(task.deletedAt).toLocaleDateString(getLocale())}</time>
          </label>
        </li>)}</ul>
        {standalone && <p className="text-muted-foreground">{t('A subtask will be restored on its own while its parent stays in Trash. Select both to keep them together.')}</p>}
        <button type="button" className={BUTTON} disabled={saving || !selected.length} onClick={() => void restore()}>
          {t('Restore selected ({count})', { count: selected.length })}</button>
      </> : <p className="text-muted-foreground">{t('Trash is empty.')}</p>)}
      {open && !rows && !error && <p>{t('Loading…')}</p>}
      {open && error && <p role="alert" className="text-destructive">{t(error)}</p>}
    </div>
  </SettingsSection>;
}
