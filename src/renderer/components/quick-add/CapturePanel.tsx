import { captureError } from './captureErrors';
import { useT } from "../../lib/i18n";
import { useEffect, useRef, useState } from 'react';
import { formatISO } from 'date-fns';
import type { CaptureDraft, CaptureRow, CaptureSource } from '../../../types/capture';
import { CaptureHistory, CaptureOptions } from './CaptureOptions';
import { displayQuestion, previewRow } from './captureDates';

const EDIT = 'rounded border border-border bg-background px-2 py-1 text-foreground';
const BUTTON = 'rounded px-2 py-1 text-xs hover:bg-accent disabled:opacity-45';
const PRIMARY = 'rounded bg-foreground px-3 py-1.5 text-xs text-background disabled:opacity-45';

type Props = {
  initial: CaptureDraft;
  onManual: (draft: CaptureDraft | null) => void;
  openCount: number;
};

export function CapturePanel({ initial, onManual, openCount }: Props) {
  const t = useT();
  const [draft, setDraft] = useState(initial);
  const [history, setHistory] = useState(false);
  const [phase, setPhase] = useState<'idle' | 'running' | 'applying'>('idle');
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(true);
  const live = useRef(initial);
  const active = useRef<string | null>(null);
  const pending = useRef(Promise.resolve());
  const textarea = useRef<HTMLTextAreaElement>(null);
  const locked = phase !== 'idle';
  const selected = draft.rows.filter(row => row.selected);
  const actionable = selected.length > 0 && selected.every(row => row.title.trim() && !row.question
    && (!row.operation || row.operation === 'create' || row.target)) && !draft.uncovered?.length;

  useEffect(() => {
    textarea.current?.focus();
  }, [openCount]);

  useEffect(() => {
    window.quickAdd.resize(history || draft.rows.length || draft.uncovered?.length ? 590 : 285);
  }, [history, draft.rows.length, draft.uncovered?.length, openCount]);

  // Send every revision in order. A newer durable save covers earlier failed writes.
  function change(patch: Partial<CaptureDraft>) {
    const next = { ...live.current, ...patch, revision: live.current.revision + 1 };
    live.current = next;
    setDraft(next);
    setSaved(false);
    setError('');
    const write = pending.current.catch(() => {}).then(() => window.quickAdd.saveCapture(next));
    pending.current = write;
    void write.then(() => {
      if (live.current === next) { setSaved(true); }
    }).catch(reason => {
      if (live.current === next) { setError(String(reason)); }
    });
    return write;
  }

  async function openSource(source: CaptureSource) {
    // Preserve unsubmitted work when inspecting history from an existing draft.
    if (live.current.text.trim()) { return; }
    await change({ text: source.text, anchor: source.at, sourceId: source.id, rows: [], uncovered: [], retainSource: false });
    setHistory(false);
    requestAnimationFrame(() => textarea.current?.focus());
  }

  function editRow(index: number, patch: Partial<CaptureRow>) {
    const rows = live.current.rows.map((row, i) => i === index ? { ...row, ...patch } : row);
    void change({ rows });
  }

  async function generate() {
    if (active.current || !live.current.text.trim()) { return; }
    const attempt = crypto.randomUUID();
    active.current = attempt;
    setPhase('running');
    setError('');
    try {
      // Preserve the clock anchor when retrying the same text on another day.
      const anchor = live.current.anchor ?? formatISO(new Date());
      await change({ anchor });
      if (active.current !== attempt) { return; }
      const { id, revision } = live.current;
      const reply = await window.quickAdd.generateCapture({ id, revision }, attempt);
      if (active.current !== attempt) { return; }
      await change({ rows: reply.tasks.map(task => previewRow(task, anchor)), uncovered: reply.uncovered ?? [] });
    } catch (reason) {
      if (active.current === attempt) { setError(String(reason)); }
    } finally {
      if (active.current === attempt) { active.current = null; setPhase('idle'); }
    }
  }

  async function cancel() {
    const attempt = active.current;
    if (!attempt) { return; }
    active.current = null;
    setPhase('idle');
    try { await window.quickAdd.cancelCapture(attempt); }
    catch (reason) { setError(String(reason)); }
  }

  async function apply(action: 'tasks' | 'source') {
    if (locked || (action === 'tasks' ? !actionable : !live.current.text.trim())) { return; }
    setPhase('applying');
    setError('');
    try {
      await pending.current;
      const { id, revision } = live.current;
      const ids = action === 'tasks'
        ? await window.quickAdd.applyCapture({ id, revision })
        : await window.quickAdd.saveSourceOnly({ id, revision });
      onManual(null);
      if (ids.length === 1) { window.quickAdd.navigateToTask(ids[0]); }
      else { window.quickAdd.hide(); }
    } catch (reason) {
      setError(String(reason));
      setPhase('idle');
    }
  }

  async function leave(destination: 'manual' | 'hide') {
    try {
      await pending.current;
      if (destination === 'manual') { onManual(live.current); }
      else { window.quickAdd.hide(); }
    } catch (reason) { setError(String(reason)); }
  }

  return (
    <section role="dialog" aria-label={t("AI Quick Capture")}
      className="m-1 flex h-[calc(100vh-8px)] flex-col gap-2 rounded-xl border border-border bg-background p-3 text-sm text-foreground"
      onKeyDown={event => {
        if (event.key === 'Escape') { event.preventDefault(); void leave('hide'); }
        if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !locked) {
          event.preventDefault();
          if (!draft.rows.length) { void generate(); }
        }
      }}>
      {history ? <CaptureHistory back={() => setHistory(false)} canOpen={!draft.text.trim()} open={openSource} /> : <>
      <header data-tauri-drag-region="deep" className="flex select-none items-center justify-between">
        <h1 className="font-medium">{t("AI Quick Capture")}</h1>
        <button className={BUTTON} disabled={locked} onClick={() => setHistory(true)}>{t("Saved sources")}</button>
        <button className={BUTTON} disabled={locked} onClick={() => void leave('manual')}>{t("Manual Quick Add")}</button>
      </header>
      <textarea ref={textarea} aria-label={t("Capture text")} placeholder={t("For example, call Anna tomorrow at 10:00 and buy tickets on Friday")}
        className={`${EDIT} min-h-16 w-full resize-none`} rows={draft.rows.length ? 2 : 5}
        value={draft.text} readOnly={locked} onChange={event => {
          const text = event.target.value;
          void change({ text, rows: [], uncovered: [], sourceId: text.trim() ? live.current.sourceId : null,
            anchor: text.trim() ? live.current.anchor ?? formatISO(new Date()) : null });
        }} />
      {(draft.rows.length > 0 || !!draft.uncovered?.length) && <div className="min-h-0 flex-1 space-y-3 overflow-auto">
        {draft.rows.map((row, index) => (
          <fieldset key={index} disabled={locked} className="space-y-2 rounded border border-border p-2 text-xs">
            <div className="flex items-center gap-2">
              <input type="checkbox" checked={row.selected} aria-label={t("Include task {n}", { n: index + 1 })}
                onChange={event => editRow(index, { selected: event.target.checked })} />
              <input className={`${EDIT} min-w-0 flex-1`} aria-label={t("Task {n} title", { n: index + 1 })} value={row.title} readOnly={row.operation === 'update'}
                title={row.operation === 'update' ? t('Proposed change to the selected task') : undefined}
                onChange={event => editRow(index, { title: event.target.value })} />
            </div>
            <p className="break-words text-muted-foreground">“{row.evidence}”</p>
            <div className="flex flex-wrap gap-2">
              <label>{t("Due")} <input className={EDIT} type="text" placeholder={t("YYYY-MM-DD")} size={11} value={row.date} onChange={e => editRow(index, { date: e.target.value })} /></label>
              <label>{t("Time")} <input className={EDIT} type="text" placeholder={t("HH:MM")} size={5} value={row.time} onChange={e => editRow(index, { time: e.target.value })} /></label>
              <label>{t("Reminder")} <select className={EDIT} value={row.offset} onChange={e => editRow(index, { offset: e.target.value })}>
                <option value="">{t("Task default")}</option><option value="at_due">{t("At due time")}</option><option value="15m">{t("15 minutes before")}</option>
                <option value="1h">{t("1 hour before")}</option><option value="1d">{t("1 day before")}</option>
              </select></label>
              <label>{t("Repeat every")} <input type="number" min={1} max={10080} className={`${EDIT} w-16`} value={row.interval}
                onChange={e => editRow(index, { interval: e.target.value })} /> {t("min")}</label>
            </div>
            <CaptureOptions row={row} rows={draft.rows} edit={patch => editRow(index, patch)} />
            {row.question && <div className="flex items-center justify-between gap-2">
              <span>{displayQuestion(row.question)}</span><button className={BUTTON} onClick={() => editRow(index, { question: '' })}>{t("Confirm fields")}</button>
            </div>}
          </fieldset>
        ))}
        {(draft.uncovered ?? []).map((text, i) => <div key={i} className="rounded border border-border p-2 text-xs">
          <p>{t("Unprocessed text ·")} {text}</p>
          <button className={BUTTON} disabled={locked || draft.rows.length >= 32} onClick={() => void change({
            rows: [...draft.rows, { selected: true, title: text, evidence: text, date: '', time: '', interval: '', offset: '', question: '' }],
            uncovered: draft.uncovered?.filter((_, j) => i !== j),
          })}>{t("Add as task")}</button><button className={BUTTON} disabled={locked} onClick={() => void change({
            uncovered: draft.uncovered?.filter((_, j) => i !== j),
          })}>{t("Dismiss text")}</button>
        </div>)}
      </div>}
      {draft.rows.length > 0 && <label className="flex items-center gap-2 text-xs"><input type="checkbox" disabled={locked}
        checked={draft.retainSource ?? false} onChange={e => void change({ retainSource: e.target.checked })} />{t("Keep original in saved sources")}</label>}
      {error && <div className="flex items-center justify-between gap-2">
        <p role="alert" className="max-h-16 overflow-auto break-words text-xs text-destructive">{captureError(error)}</p>
        {!saved && !locked && <button className={BUTTON} onClick={() => void change({})}>{t("Retry save")}</button>}
      </div>}
      <footer className="mt-auto flex items-center justify-between gap-2 text-xs">
        <span role="status" className="text-muted-foreground">{phase === 'running' ? t('Analyzing…') : phase === 'applying' ? t('Applying changes…') : saved ? '' : t('Saving draft…')}</span>
        <button className={BUTTON} disabled={locked || !draft.text.trim() || !saved} onClick={() => void apply('source')}>{t("Save source only")}</button>
        {phase === 'running' ? <button className={BUTTON} onClick={() => void cancel()}>{t("Cancel")}</button>
          : draft.rows.length > 0 ? <button className={PRIMARY} disabled={locked || !actionable || !saved} onClick={() => void apply('tasks')}>{selected.some(row => row.operation === 'update' || row.operation === 'subtask') ? t('Apply selected') : t('Create selected')} ({selected.length})</button>
            : <button className={PRIMARY} disabled={locked || !draft.text.trim()} onClick={() => void generate()}>{t("Preview tasks")}</button>}
      </footer></>}
    </section>
  );
}
