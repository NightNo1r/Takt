import { captureError } from './captureErrors';
import { useT, getLocale } from "../../lib/i18n";
import { useEffect, useState } from 'react';
import type { CaptureAction, CaptureRow, CaptureSource, CaptureTarget } from '../../../types/capture';
import { ReminderRulesEditor } from '../ReminderRulesEditor';

const FIELD = 'rounded border border-border bg-background px-1 py-0.5';
const BUTTON = 'rounded px-2 py-1 hover:bg-accent disabled:opacity-45';

function PlanField({ type, value, onChange }: { type: 'date' | 'time'; value?: string; onChange: (value: string) => void }) {
  const t = useT();
  // WebKit can paint a sample time when a native picker has no value.
  return <label>{t(type === 'date' ? 'Plan date' : 'Plan time')} <span className="relative inline-flex">
    <input type={type} className={`${FIELD} peer`} value={value ?? ''} onChange={e => onChange(e.target.value)} />
    {!value && <span aria-hidden="true" className="pointer-events-none absolute inset-px rounded bg-background px-1 py-0.5 text-muted-foreground peer-focus:hidden">
      {t(type === 'date' ? 'YYYY-MM-DD' : 'HH:MM')}
    </span>}
  </span></label>;
}

export function CaptureOptions({ row, rows, edit }: { row: CaptureRow; rows: CaptureRow[]; edit: (patch: Partial<CaptureRow>) => void }) {
  const t = useT();
  const operation = row.operation || 'create';
  const [targets, setTargets] = useState<CaptureTarget[]>([]);
  const [error, setError] = useState('');
  const query = row.reference ?? '';
  // Resolve the reference locally. Only an explicit selection authorizes a target.
  useEffect(() => {
    if (operation === 'create' || row.target) { return; }
    let current = true;
    setTargets([]);
    setError('');
    const timer = setTimeout(() => {
      window.quickAdd.findCaptureTargets(query).then(items => {
        if (current) { setTargets(items); }
      }).catch(reason => { if (current) { setError(String(reason)); } });
    }, 150);
    return () => { current = false; clearTimeout(timer); };
  }, [operation, query, row.target]);

  const dailyTimes = row.reminderRules?.filter(rule => rule.kind === 'daily').map(rule => rule.time) ?? [];
  const deadlines = rows.map((event, i) => ({ event, number: i + 1 }))
    .filter(({ event, number }) => event !== row && ((event.date && event.time) || number === row.reminderUntilTask));
  const hasExtras = Boolean(row.planDate || row.recurrence || row.priority || row.reminderTimes
    || row.reminderRules?.length || operation !== 'create');
  return <details open={hasExtras || undefined}>
    <summary className="cursor-pointer">{t("Planning, reminders and existing tasks")}</summary>
    <div className="mt-2 flex flex-wrap items-center gap-2">
      <PlanField type="date" value={row.planDate} onChange={planDate => edit({ planDate })} />
      <PlanField type="time" value={row.planTime} onChange={planTime => edit({ planTime })} />
      <label>{t("Priority")} <select className={FIELD} value={row.priority ?? ''} onChange={e => edit({ priority: e.target.value })}>
        <option value="">{t("Unspecified")}</option>{['low', 'medium', 'high'].map(p => <option key={p} value={p}>{t(p)}</option>)}
      </select></label>
      <label>{t("Task recurrence")} <input className={FIELD} placeholder={t("e.g. every 2 weeks")} value={row.recurrence ?? ''} onChange={e => edit({ recurrence: e.target.value })} /></label>
      <label>{t("Alerts on due day")} <input className={FIELD} placeholder="09:00, 18:00" value={row.reminderTimes ?? ''} onChange={e => edit({ reminderTimes: e.target.value })} /></label>
      {dailyTimes.length > 0 && <span>{t('Daily at {time}', { time: dailyTimes.join(', ') })}</span>}
      {dailyTimes.length > 0 && deadlines.length > 0 && <label>{t('Stop daily reminders')} <select className={FIELD}
        aria-label={t('Stop daily reminders')} value={row.reminderUntilTask ?? ''}
        onChange={e => edit({ reminderUntilTask: Number(e.target.value) || null })}>
        <option value="">{t('No end')}</option>
        {deadlines.map(({ event, number }) => <option key={number} value={number}>{event.title} · {event.date} {event.time}</option>)}
      </select></label>}
      <ReminderRulesEditor rules={row.reminderRules ?? []} hasPlan={Boolean(row.planDate) || operation === 'update'} hasDue={Boolean(row.date) || operation === 'update'} onChange={reminderRules => edit({
        reminderRules, reminderUntilTask: reminderRules.some(rule => rule.kind === 'daily') ? row.reminderUntilTask : null,
      })} />
      <label>{t("Action")} <select className={FIELD} value={operation}
        onChange={e => edit({ operation: e.target.value as CaptureAction, target: null })}>
        <option value="create">{t("Create task")}</option><option value="update">{t("Update existing task")}</option><option value="subtask">{t("Create subtask")}</option>
      </select></label>
      {operation !== 'create' && (row.target
        ? <button className={BUTTON} onClick={() => edit({ target: null })}>{t("Change target ·")} {row.target.title}</button>
        : <><label>{t("Find task")} <input className={FIELD} value={query} onChange={e => edit({ reference: e.target.value })} /></label>
          <select aria-label={t("Select target task")} className={FIELD} value=""
            onChange={e => edit({ target: targets.find(task => task.id === e.target.value) ?? null })}>
            <option value="">{t("Select a task…")}</option>{targets.map(task => <option key={task.id} value={task.id}>{task.title} · {task.id.slice(0, 8)}</option>)}
          </select>{error && <span role="alert">{captureError(error)}</span>}</>)}
    </div>
  </details>;
}

export function CaptureHistory({ back, open, canOpen }: {
  back: () => void; open: (source: CaptureSource) => Promise<void>; canOpen: boolean;
}) {
  const [sources, setSources] = useState<CaptureSource[]>([]);
  const t = useT();
  const [next, setNext] = useState<number>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState('');
  const [cursor, setCursor] = useState<number>();
  // The cursor survives deletion of the last visible source.
  useEffect(() => {
    let current = true;
    setBusy(true);
    window.quickAdd.getCaptureHistory(cursor).then(page => {
      if (current) {
        setSources(old => cursor === undefined ? page : [...old, ...page]);
        setNext(page.length === 25 ? page[page.length - 1].cursor : undefined);
      }
    }).catch(reason => { if (current) { setError(String(reason)); } })
      .finally(() => { if (current) { setBusy(false); } });
    return () => { current = false; };
  }, [cursor]);
  async function forget(id: string) {
    try {
      await window.quickAdd.forgetCaptureSource(id);
      setSources(list => list.filter(source => source.id !== id));
    } catch (reason) { setError(String(reason)); }
  }
  return <><header data-tauri-drag-region="deep" className="flex select-none items-center justify-between"><h1>{t("Saved capture sources")}</h1><button className={BUTTON} onClick={back}>{t("Back")}</button></header>
    {!canOpen && <p className="text-xs text-muted-foreground">{t("Finish or save your current draft before reopening a source.")}</p>}
    <div className="space-y-2 overflow-auto text-xs">{sources.map(source => <article key={source.id} className="rounded border border-border p-2">
      <div className="flex justify-between"><time>{new Date(source.at).toLocaleString(getLocale())}</time><button className={BUTTON} onClick={() => void forget(source.id)}>{t("Delete source")}</button></div>
      <p className="whitespace-pre-wrap break-words">{source.text}</p>
      <button className={BUTTON} disabled={!canOpen || busy} onClick={() => {
        setBusy(true);
        void open(source).catch(reason => setError(String(reason))).finally(() => setBusy(false));
      }}>{t("Open in Capture")}</button>
      {source.tasks.map(task => <button key={task.id} className={BUTTON} disabled={!task.title}
        onClick={() => window.quickAdd.navigateToTask(task.id)}>{task.title ?? t('Deleted task')}</button>)}
    </article>)}
      {next !== undefined && <button className={BUTTON} disabled={busy} onClick={() => setCursor(next)}>{t("Load more")}</button>}
      {!busy && !sources.length && !error && <p>{t("No saved sources.")}</p>}{error && <p role="alert">{captureError(error)}</p>}
    </div></>;
}
