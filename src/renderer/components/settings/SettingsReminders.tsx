import { t } from '../../lib/i18n';
import { useCallback, useEffect, useState } from 'react';

import type { RemindersSyncFilter, RemindersSyncStatusPayload } from '../../../types/ipc';
import { getUntask } from '../../lib/untask';
import { ReminderTimes } from '../ReminderTimes';
import { SegmentedControl } from './SegmentedControl';
import { SettingsRow } from './SettingsRow';
import { SettingsSection } from './SettingsSection';
import { AppleSyncConnection } from './AppleSyncConnection';
import { SettingsCalendar } from './SettingsCalendar';
import { ReminderHistory } from './ReminderHistory';

type ReminderOffset = 'at_due' | '15m' | '1h' | '1d';

type SettingsRemindersProps = {
  setError: (error: string | null) => void;
  setNotice: (notice: string | null) => void;
};

function formatRelativeTime(isoString: string): string {
  const diff = Date.now() - new Date(isoString).getTime();
  const seconds = Math.floor(diff / 1000);
  if (seconds < 60) return t('just now');
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return t('{count}m ago', { count: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return t('{count}h ago', { count: hours });
  const days = Math.floor(hours / 24);
  return t('{count}d ago', { count: days });
}

// ─── Notification settings keys (must match defaultSettings.ts) ───
const NOTIFICATIONS_ENABLED_KEY = 'notifications.enabled';
const NOTIFICATIONS_DEFAULT_OFFSET_KEY = 'notifications.default_offset';
const NOTIFICATIONS_SOUND_KEY = 'notifications.sound';
const DAILY_TIMES_KEY = 'notifications.daily_times';
const BOARD_WEEKDAYS_KEY = 'notifications.board_weekdays';
const WEEKDAY_NAMES = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const ALL_WEEKDAYS = WEEKDAY_NAMES.map((_, index) => index + 1);

const OFFSET_LABELS: Record<ReminderOffset, string> = {
  at_due: 'At due time',
  '15m': '15 min before',
  '1h': '1 hour before',
  '1d': '1 day before',
};

export const SettingsReminders = ({ setError, setNotice }: SettingsRemindersProps) => {
  // ─── Notification state ─────────────────────────────────────
  const [notifEnabled, setNotifEnabled] = useState(true);
  const [notifDefaultOffset, setNotifDefaultOffset] = useState<ReminderOffset>('at_due');
  const [notifSound, setNotifSound] = useState(true);
  const [boardDays, setBoardDays] = useState<number[]>(ALL_WEEKDAYS);
  const [savingDays, setSavingDays] = useState(false);
  const [dailyTimes, setDailyTimes] = useState<string[]>([]);
  const [notifPermission, setNotifPermission] = useState<'granted' | 'denied' | 'unknown'>('unknown');
  const [notifLoading, setNotifLoading] = useState(true);

  // Load notification settings on mount
  useEffect(() => {
    const load = async () => {
      try {
        const api = getUntask();
        const [enabledVal, offsetVal, soundVal, timesVal, daysVal] = await Promise.all([
          api.settings.get(NOTIFICATIONS_ENABLED_KEY),
          api.settings.get(NOTIFICATIONS_DEFAULT_OFFSET_KEY),
          api.settings.get(NOTIFICATIONS_SOUND_KEY),
          api.settings.get(DAILY_TIMES_KEY),
          api.settings.get(BOARD_WEEKDAYS_KEY),
        ]);
        setNotifEnabled(enabledVal !== 'false');
        if (offsetVal && offsetVal in OFFSET_LABELS) {
          setNotifDefaultOffset(offsetVal as ReminderOffset);
        }
        setNotifSound(soundVal !== 'false');
        setDailyTimes(JSON.parse(timesVal ?? '[]'));
        if (daysVal) { setBoardDays(JSON.parse(daysVal)); }

        // Probe permission
        const result = await api.notifications.probePermission();
        setNotifPermission(result.status);
      } catch {
        // Silently fail — settings will use defaults
      } finally {
        setNotifLoading(false);
      }
    };
    void load();
  }, []);

  async function toggleBoardDay(day: number) {
    // Update only weekdays so a change to the review times stays independent.
    const days = boardDays.includes(day) ? boardDays.filter(item => item !== day) : [...boardDays, day].sort();
    setSavingDays(true);
    setError(null);
    try {
      await getUntask().settings.set(BOARD_WEEKDAYS_KEY, JSON.stringify(days));
      setBoardDays(days);
    } catch (error) {
      setError(error instanceof Error ? error.message : t('Could not update reminders.'));
    } finally { setSavingDays(false); }
  }

  const handleNotifToggle = useCallback(async (value: 'on' | 'off') => {
    const next = value === 'on';
    setNotifEnabled(next);
    setNotice(null);
    setError(null);

    try {
      await getUntask().settings.set(NOTIFICATIONS_ENABLED_KEY, String(next));
      if (next) {
        // Fire test notification to trigger macOS permission dialog.
        // fireTest returns the permission result directly (no separate probe needed).
        const result = await getUntask().notifications.fireTest();
        setNotifPermission(result.status);
        setNotice(t('Notifications enabled.'));
      } else {
        setNotice(t('Notifications disabled.'));
      }
    } catch (e) {
      setNotifEnabled(!next);
      setError(e instanceof Error ? e.message : t('Failed to toggle notifications.'));
    }
  }, [setError, setNotice]);

  const handleNotifOffsetChange = useCallback(async (offset: ReminderOffset) => {
    const prev = notifDefaultOffset;
    setNotifDefaultOffset(offset);
    try {
      await getUntask().settings.set(NOTIFICATIONS_DEFAULT_OFFSET_KEY, offset);
    } catch {
      setNotifDefaultOffset(prev);
    }
  }, [notifDefaultOffset]);

  const handleNotifSoundToggle = useCallback(async (value: 'on' | 'off') => {
    const next = value === 'on';
    setNotifSound(next);
    try {
      await getUntask().settings.set(NOTIFICATIONS_SOUND_KEY, String(next));
    } catch {
      setNotifSound(!next);
    }
  }, []);

  const handleOpenNotifSettings = useCallback(() => {
    void getUntask().notifications.openSettings();
  }, []);

  // ─── Apple Reminders state ──────────────────────────────────
  const [enabled, setEnabled] = useState(false);
  const [authorized, setAuthorized] = useState(false);
  const [sourceId, setSourceId] = useState<string | null>(null);
  const [linkedAccount, setLinkedAccount] = useState<string | null>(null);
  const [hasLinkedList, setHasLinkedList] = useState(false);
  const [syncFilter, setSyncFilter] = useState<RemindersSyncFilter>('due_date_only');
  const [importEnabled, setImportEnabled] = useState(true);
  const [syncedCount, setSyncedCount] = useState(0);
  const [lastSyncAt, setLastSyncAt] = useState<string | null>(null);
  const [syncStatus, setSyncStatus] = useState<RemindersSyncStatusPayload>({ status: 'idle' });
  const [isLoading, setIsLoading] = useState(true);
  const [isSaving, setIsSaving] = useState(false);

  const loadStatus = useCallback(async () => {
    try {
      setIsLoading(true);
      const result = await getUntask().reminders.getStatus();
      setEnabled(result.enabled);
      setHasLinkedList(result.hasLinkedList);
      setLinkedAccount(result.sourceTitle);
      setSourceId(result.sourceId);
      setAuthorized(result.authorized);
      setSyncFilter(result.syncFilter);
      setImportEnabled(result.importEnabled);
      setSyncedCount(result.syncedCount);
      setLastSyncAt(result.lastSyncAt);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load reminders status.'));
    } finally {
      setIsLoading(false);
    }
  }, [setError]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  // Listen for live sync status updates
  useEffect(() => {
    const unsub = getUntask().reminders.onSyncStatus((payload) => {
      setSyncStatus(payload);
      if (payload.status === 'idle') {
        // Refresh counts after sync completes
        void loadStatus();
      }
    });
    return unsub;
  }, [loadStatus]);

  const handleFilterChange = useCallback(
    async (filter: RemindersSyncFilter) => {
      const previousFilter = syncFilter;
      setSyncFilter(filter);
      setNotice(null);
      setError(null);

      try {
        setIsSaving(true);
        await getUntask().reminders.setFilter(filter);
        const labels: Record<RemindersSyncFilter, string> = {
          due_date_only: t('Tasks with due dates'),
          today: t('Today + due dates'),
          all: t('All active tasks'),
        };
        setNotice(t('Sync filter set to "{filter}".', { filter: labels[filter] }));
      } catch (e) {
        setSyncFilter(previousFilter);
        setError(e instanceof Error ? e.message : t('Failed to update sync filter.'));
      } finally {
        setIsSaving(false);
      }
    },
    [syncFilter, setError, setNotice],
  );

  const handleImportToggle = useCallback(
    async (value: 'on' | 'off') => {
      const nextEnabled = value === 'on';
      const previousEnabled = importEnabled;
      setImportEnabled(nextEnabled);
      setNotice(null);
      setError(null);

      try {
        setIsSaving(true);
        await getUntask().reminders.setImport(nextEnabled);
        setNotice(nextEnabled ? t('Import from Reminders enabled.') : t('Import from Reminders disabled.'));
      } catch (e) {
        setImportEnabled(previousEnabled);
        setError(e instanceof Error ? e.message : t('Failed to update import setting.'));
      } finally {
        setIsSaving(false);
      }
    },
    [importEnabled, setError, setNotice],
  );

  const handleForceSync = useCallback(async () => {
    setNotice(null);
    setError(null);

    try {
      setIsSaving(true);
      await getUntask().reminders.forceSync();
      setNotice(t('Sync complete.'));
      void loadStatus();
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Sync failed.'));
    } finally {
      setIsSaving(false);
    }
  }, [setError, setNotice, loadStatus]);

  const handleImportFromReminders = useCallback(async () => {
    setNotice(null);
    setError(null);

    try {
      setIsSaving(true);
      await getUntask().reminders.pullOnly();
      setNotice(t('Import complete.'));
      void loadStatus();
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Import failed.'));
    } finally {
      setIsSaving(false);
    }
  }, [setError, setNotice, loadStatus]);

  const statusHint = (() => {
    if (!enabled) return t('Sync tasks with the Takt reminders list. Choose your iCloud account for access across Apple devices.');
    if (syncStatus.status === 'syncing') return t('Syncing...');
    if (syncStatus.status === 'error') return t(syncStatus.message ?? 'Sync error.');

    const parts: string[] = [];
    if (linkedAccount) { parts.push(linkedAccount); }
    parts.push(t(syncedCount === 1 ? '{count} task synced' : '{count} tasks synced', { count: syncedCount }));
    if (lastSyncAt) parts.push(t('last sync {time}', { time: formatRelativeTime(lastSyncAt) }));
    return parts.join(' · ');
  })();

  return (
    <div role="tabpanel" id="settings-panel-reminders" className="space-y-3">
      <SettingsSection title={t('Notifications')}>
        <SettingsRow
          label={t('Notifications')}
          hint={
            notifPermission === 'denied' && notifEnabled
              ? (
                <span className="text-amber-500">
                  {t('Notifications are blocked by macOS.')}{' '}
                  <button
                    type="button"
                    className="underline hover:text-amber-400"
                    onClick={handleOpenNotifSettings}
                  >
                    {t('Open System Settings')}
                  </button>
                </span>
              )
              : t('Get reminders when tasks are due.')
          }
          loading={notifLoading}
        >
          <SegmentedControl
            options={[
              { value: 'on' as const, label: t('On') },
              { value: 'off' as const, label: t('Off') },
            ]}
            value={notifEnabled ? 'on' : 'off'}
            onChange={(v) => void handleNotifToggle(v as 'on' | 'off')}
          />
        </SettingsRow>

        {notifEnabled && (
          <>
            {!notifLoading && (
              <div className="space-y-2 px-2 py-2">
                <fieldset disabled={savingDays} className="space-y-1">
                  <legend className="text-xs">{t('Board check-in days')}</legend>
                  <div className="flex flex-wrap gap-2">
                    {WEEKDAY_NAMES.map((name, i) => <label key={name} className="flex items-center gap-1 text-xs">
                      <input type="checkbox" checked={boardDays.includes(i + 1)}
                        onChange={() => void toggleBoardDay(i + 1)} />{t(name)}
                    </label>)}
                  </div>
                </fieldset>
                <ReminderTimes label={t('Board check-in times')} times={dailyTimes} onChange={async times => {
                  await getUntask().settings.set(DAILY_TIMES_KEY, JSON.stringify(times));
                  setDailyTimes(times);
                }} />
              </div>
            )}
            <SettingsRow
              label={t('Default reminder')}
              hint={t('New tasks with a due date will use this reminder.')}
            >
              <SegmentedControl
                options={[
                  { value: 'at_due' as const, label: t('At due') },
                  { value: '15m' as const, label: t('15m') },
                  { value: '1h' as const, label: t('1h') },
                  { value: '1d' as const, label: t('1d') },
                ]}
                value={notifDefaultOffset}
                onChange={(v) => void handleNotifOffsetChange(v as ReminderOffset)}
              />
            </SettingsRow>

            <SettingsRow
              label={t('Sound')}
              hint={t('Play a sound with notifications.')}
            >
              <SegmentedControl
                options={[
                  { value: 'on' as const, label: t('On') },
                  { value: 'off' as const, label: t('Off') },
                ]}
                value={notifSound ? 'on' : 'off'}
                onChange={(v) => void handleNotifSoundToggle(v as 'on' | 'off')}
              />
            </SettingsRow>
          </>
        )}
      </SettingsSection>

      <ReminderHistory setError={setError} setNotice={setNotice} />

      <SettingsSection title={t('Apple Reminders')}>
        <AppleSyncConnection service="reminders" enabled={enabled} authorized={authorized}
          hint={statusHint} linked={hasLinkedList} sourceId={sourceId} busy={isSaving || isLoading}
          setBusy={setIsSaving} reload={loadStatus} setError={setError} />

        {enabled && (
          <>
            <SettingsRow
              label={t('Which tasks sync')}
              hint={t('Choose which Takt tasks appear in Reminders.')}
            >
              <SegmentedControl
                options={[
                  { value: 'due_date_only' as const, label: t('Due dates') },
                  { value: 'today' as const, label: t('Today + due') },
                  { value: 'all' as const, label: t('All active') },
                ]}
                value={syncFilter}
                onChange={(v) => void handleFilterChange(v as RemindersSyncFilter)}
                disabled={isSaving}
              />
            </SettingsRow>

            <SettingsRow
              label={t('Auto-import')}
              hint={t('Pull reminders added to Takt list in Apple Reminders.')}
            >
              <SegmentedControl
                options={[
                  { value: 'on' as const, label: t('On') },
                  { value: 'off' as const, label: t('Off') },
                ]}
                value={importEnabled ? 'on' : 'off'}
                onChange={(v) => void handleImportToggle(v as 'on' | 'off')}
                disabled={isSaving}
              />
            </SettingsRow>

            <SettingsRow
              label={t('Sync now')}
              hint={t('Push Takt changes to Reminders and pull any changes back.')}
            >
              <button
                type="button"
                className="rounded-md border border-border/60 px-2 py-1 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
                onClick={() => void handleForceSync()}
                disabled={isSaving || syncStatus.status === 'syncing'}
              >
                {syncStatus.status === 'syncing' ? t('Syncing...') : t('Sync')}
              </button>
            </SettingsRow>

            <SettingsRow
              label={t('Import now')}
              hint={t('Pull reminders from Apple Reminders without pushing changes.')}
            >
              <button
                type="button"
                className="rounded-md border border-border/60 px-2 py-1 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
                onClick={() => void handleImportFromReminders()}
                disabled={isSaving || syncStatus.status === 'syncing'}
              >
                {t('Import')}
              </button>
            </SettingsRow>
          </>
        )}
      </SettingsSection>
      <SettingsCalendar setError={setError} />
    </div>
  );
};
