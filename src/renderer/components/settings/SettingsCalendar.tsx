import { t, getLocale } from '../../lib/i18n';
import { useCallback, useEffect, useState } from 'react';
import type { CalendarStatus } from '../../../types/ipc';
import { getUntask } from '../../lib/untask';
import { AppleSyncConnection } from './AppleSyncConnection';
import { SettingsRow } from './SettingsRow';
import { SettingsSection } from './SettingsSection';

export function SettingsCalendar({ setError }: { setError: (message: string | null) => void }) {
  const [status, setStatus] = useState<CalendarStatus | null>(null);
  const [saving, setSaving] = useState(false);
  const load = useCallback(async () => {
    try {
      setStatus(await getUntask().calendar.getStatus());
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    }
  }, [setError]);
  useEffect(() => {
    void load();
    // Receive changes from the same worker that commits incoming and outgoing edits.
    return getUntask().calendar.onSyncStatus(event => {
      if (event.status !== 'syncing') { void load(); }
    });
  }, [load]);

  async function sync() {
    setSaving(true);
    setError(null);
    try { await getUntask().calendar.sync(); } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally { await load(); setSaving(false); }
  }

  const details = [status?.sourceTitle, status?.enabled ? t('{count} linked', { count: status.syncedCount }) : '',
    status?.lastSyncAt ? t('Last synced {date}', { date: new Date(status.lastSyncAt).toLocaleString(getLocale()) }) : ''].filter(Boolean).join(' · ');
  return (
    <SettingsSection title={t('Apple Calendar')}>
      <AppleSyncConnection service="calendar" enabled={status?.enabled ?? false} authorized={status?.authorized ?? false}
        hint={t('Dated tasks and events in the Takt calendar sync both ways. Recurring events appear as individual tasks 30 days ahead. Edits affect one occurrence. Removing an event clears its task deadline.')}
        linked={Boolean(status?.calendarId)} sourceId={status?.sourceId ?? null} busy={!status || saving}
        setBusy={setSaving} reload={load} setError={setError} />
      {status?.enabled && <>
        <SettingsRow label={t('Sync now')} hint={details}>
          <button type="button" className="rounded border px-2 py-1 text-xs disabled:opacity-40" disabled={saving}
            onClick={() => void sync()}>{t('Sync')}</button>
        </SettingsRow>
        {status.lastError && <p role="alert" className="px-2 text-xs text-destructive">{t(status.lastError)}</p>}
        {status.skippedRecurring > 0 && <p className="px-2 text-xs text-muted-foreground">
          {t('Series without a stable occurrence ID:')} {status.skippedRecurring}.
        </p>}
      </>}
    </SettingsSection>
  );
}
