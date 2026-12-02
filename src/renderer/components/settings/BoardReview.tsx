import { useEffect, useState } from 'react';
import { boardReview, type Proposal, type Schedule } from '../../lib/boardReview';
import { getLocale, useT } from '../../lib/i18n';
import { SettingsSection } from './SettingsSection';

const BUTTON = 'rounded border border-border px-2 py-1 text-xs disabled:opacity-50';

export function BoardReview() {
  const t = useT();
  const [config, setConfig] = useState<Schedule>();
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [selected, setSelected] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);

  useEffect(() => boardReview.onChange(() => setRefresh(n => n + 1)), []);
  useEffect(() => {
    let current = true;
    Promise.all([boardReview.schedule(), boardReview.list()]).then(([next, rows]) => {
      if (!current) { return; }
      setConfig(next);
      setProposals(rows);
      setSelected(ids => ids.filter(id => rows.some(row => row.id === id)));
    }).catch(reason => { if (current) { setError(String(reason)); } });
    return () => { current = false; };
  }, [refresh]);

  async function change(operation: () => Promise<unknown>) {
    setBusy(true);
    setError('');
    try { await operation(); }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setRefresh(n => n + 1); setBusy(false); }
  }

  return <SettingsSection title={t('Board review')}>
    <div className="space-y-2 p-2 text-xs">
      <p className="text-muted-foreground">{t('Weekly review sends up to 100 open task titles, IDs, statuses, priorities and dates to the selected external model. You approve each change here.')}</p>
      {config && <fieldset disabled={busy} className="space-y-2">
        <label className="flex items-center gap-2"><input type="checkbox" checked={config.enabled}
          onChange={event => void change(() => boardReview.schedule({enabled: event.target.checked}))} />{t('Weekly external review')}</label>
        <div className="flex flex-wrap items-center gap-2">
          <select aria-label={t('Weekday')} value={config.day} className={BUTTON}
            onChange={event => void change(() => boardReview.schedule({day: Number(event.target.value)}))}>
            {Array.from({ length: 7 }, (_, index) => <option key={index} value={index+1}>
              {new Intl.DateTimeFormat(getLocale(),{ weekday:'long' }).format(new Date(2026,0,5+index))}
            </option>)}
          </select>
          <input type="time" aria-label={t('Local time')} className={BUTTON} value={config.time} onChange={event => {
            if (event.target.value) { void change(() => boardReview.schedule({time: event.target.value})); }
          }} />
          {config.enabled && <button className={BUTTON} onClick={() => void change(boardReview.run)}>{t('Review now')}</button>}
        </div>
        {config.enabled && <p className="break-all text-muted-foreground">{config.model} · {config.base}</p>}
        {config.lastAttempt && <p>{t('Last attempt')} · {new Date(config.lastAttempt).toLocaleString(getLocale())}</p>}
      </fieldset>}
      {proposals.length > 0 ? <>
        <ul className="max-h-64 space-y-2 overflow-auto">{proposals.map(proposal =>
          <li key={proposal.id}><label className="flex gap-2"><input type="checkbox" className="self-start" disabled={busy}
            checked={selected.includes(proposal.id)} onChange={event => setSelected(ids =>
              event.target.checked ? [...ids,proposal.id] : ids.filter(id => id !== proposal.id))} />
            <span className="min-w-0"><strong>{t(String(proposal.operation.op))} · {proposal.title}</strong>
              <span className="block">{proposal.reason}</span>
              <code className="block break-words whitespace-pre-wrap text-muted-foreground">{JSON.stringify(Object.fromEntries(
                Object.entries(proposal.operation).filter(([key]) => !['id','op','ifRevision'].includes(key))), null, 2)}</code>
            </span></label></li>)}</ul>
        <button className={BUTTON} disabled={busy || !selected.length} onClick={() => void change(() => boardReview.apply(selected))}>{t('Apply selected')}</button>
        {' '}<button className={BUTTON} disabled={busy || !selected.length} onClick={() => void change(() => boardReview.dismiss(selected))}>{t('Dismiss selected')}</button>
      </> : config && <p className="text-muted-foreground">{t('No pending proposals.')}</p>}
      {(error || config?.error) && <p role="alert" className="text-destructive">{t(error || config?.error || '')}</p>}
    </div>
  </SettingsSection>;
}
