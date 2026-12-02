import { t, getLocale } from '../../lib/i18n';
import { useCallback, useEffect, useState } from 'react';

import type {
  BackupListWithManifestsEntry,
  BackupSettingsFrequency,
  BackupSettingsPayload,
} from '../../../types/ipc';
import { getUntask } from '../../lib/untask';
import { Button } from '../ui/button';
import { SettingsRow } from './SettingsRow';
import { SettingsSection } from './SettingsSection';
import { SettingsSelect } from './SettingsSelect';

type SettingsBackupProps = {
  setError: (error: string | null) => void;
  setNotice: (notice: string | null) => void;
};

const FREQUENCY_OPTIONS = [
  { value: 'hourly', label: 'Hourly' },
  { value: 'daily', label: 'Daily' },
  { value: 'weekly', label: 'Weekly' },
] as const;

const RETENTION_OPTIONS = [
  { value: '5', label: 'Keep 5' },
  { value: '10', label: 'Keep 10' },
  { value: '20', label: 'Keep 20' },
  { value: '30', label: 'Keep 30' },
  { value: '50', label: 'Keep 50' },
];

function formatDate(isoString: string): string {
  return new Date(isoString).toLocaleString(getLocale(), {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  });
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return t('{size} B', { size: bytes });
  if (bytes < 1024 * 1024) return t('{size} KB', { size: (bytes / 1024).toFixed(0) });
  return t('{size} MB', { size: (bytes / (1024 * 1024)).toLocaleString(getLocale(), { minimumFractionDigits: 1, maximumFractionDigits: 1, useGrouping: false }) });
}

export const SettingsBackup = ({ setError, setNotice }: SettingsBackupProps) => {
  // ─── Settings state ──────────────────────────────────────
  const [settings, setSettings] = useState<BackupSettingsPayload | null>(null);
  const [destination, setDestination] = useState('');
  const [frequency, setFrequency] = useState<BackupSettingsFrequency>('daily');
  const [retention, setRetention] = useState('10');
  const [isLoadingSettings, setIsLoadingSettings] = useState(false);

  // ─── Backup history state ────────────────────────────────
  const [backups, setBackups] = useState<BackupListWithManifestsEntry[]>([]);
  const [isLoadingBackups, setIsLoadingBackups] = useState(false);

  // ─── Action state ────────────────────────────────────────
  const [isBackingUpNow, setIsBackingUpNow] = useState(false);
  const [isImporting, setIsImporting] = useState(false);
  const [encryptedFile, setEncryptedFile] = useState<string | null>(null);
  const [passphrase, setPassphrase] = useState('');
  const [deletingPath, setDeletingPath] = useState<string | null>(null);
  const [restoringPath, setRestoringPath] = useState<string | null>(null);

  // ─── Load settings ───────────────────────────────────────
  const loadSettings = useCallback(async () => {
    setIsLoadingSettings(true);
    try {
      const s = await getUntask().backup.getSettings();
      setSettings(s);
      setDestination(s.destination);
      setFrequency(s.frequency);
      setRetention(String(s.retention));
    } finally {
      setIsLoadingSettings(false);
    }
  }, []);

  // ─── Load backup history ─────────────────────────────────
  const loadBackups = useCallback(async () => {
    setIsLoadingBackups(true);
    try {
      const result = await getUntask().backup.listWithManifests();
      setBackups(result.backups);
    } finally {
      setIsLoadingBackups(false);
    }
  }, []);

  useEffect(() => {
    void (async () => {
      try {
        setError(null);
        await Promise.all([loadSettings(), loadBackups()]);
      } catch (err) {
        setError(err instanceof Error ? err.message : t('Failed to load backup settings.'));
      }
    })();
  }, [loadSettings, loadBackups, setError]);

  // ─── Auto-save helpers ───────────────────────────────────
  const saveSettings = useCallback(
    async (patch: Partial<{ destination: string; frequency: BackupSettingsFrequency; retention: string }>) => {
      const newDestination = patch.destination ?? destination;
      const newFrequency = patch.frequency ?? frequency;
      const newRetention = patch.retention ?? retention;
      const retentionValue = Number.parseInt(newRetention, 10);

      if (Number.isNaN(retentionValue) || retentionValue < 1 || retentionValue > 50) {
        setError(t('Retention must be between 1 and 50.'));
        return;
      }

      try {
        setError(null);
        const updated = await getUntask().backup.setSettings({
          destination: newDestination,
          frequency: newFrequency,
          retention: retentionValue,
        });
        setSettings(updated);
        setDestination(updated.destination);
        setFrequency(updated.frequency);
        setRetention(String(updated.retention));
      } catch (err) {
        setError(err instanceof Error ? err.message : t('Failed to save backup settings.'));
      }
    },
    [destination, frequency, retention, setError],
  );

  // ─── Folder picker ───────────────────────────────────────
  const handlePickFolder = useCallback(async () => {
    try {
      setError(null);
      const result = await getUntask().backup.pickDestinationFolder();
      if (result.canceled || !result.destination) return;
      setDestination(result.destination);
      await saveSettings({ destination: result.destination });
    } catch (err) {
      setError(err instanceof Error ? err.message : t('Failed to choose destination folder.'));
    }
  }, [saveSettings, setError]);

  // ─── Back up now ─────────────────────────────────────────
  const handleBackUpNow = useCallback(async () => {
    try {
      setIsBackingUpNow(true);
      setError(null);
      await getUntask().backup.offsiteCreate();
      setNotice(t('Backup created.'));
      await Promise.all([loadSettings(), loadBackups()]);
    } catch (err) {
      setError(err instanceof Error ? err.message : t('Failed to create backup.'));
    } finally {
      setIsBackingUpNow(false);
    }
  }, [loadBackups, loadSettings, setError, setNotice]);

  // ─── Restore ─────────────────────────────────────────────
  const handleRestore = useCallback(
    async (backup: BackupListWithManifestsEntry) => {
      try {
        if (!await getUntask().backup.confirmAction('restore', backup.filename)) { return; }
        setRestoringPath(backup.path);
        setError(null);
        await getUntask().backup.restoreOffsite({ source: backup.path });
        setNotice(t('Backup restored. Reloading app state…'));
      } catch (err) {
        setError(err instanceof Error ? err.message : t('Failed to restore backup.'));
      } finally {
        setRestoringPath(null);
      }
    },
    [setError, setNotice],
  );

  // ─── Delete ──────────────────────────────────────────────
  const handleDelete = useCallback(
    async (backup: BackupListWithManifestsEntry) => {
      try {
        if (!await getUntask().backup.confirmAction('delete', backup.filename)) { return; }
        setDeletingPath(backup.path);
        setError(null);
        await getUntask().backup.delete({ path: backup.path });
        setNotice(t('Backup deleted.'));
        await loadBackups();
      } catch (err) {
        setError(err instanceof Error ? err.message : t('Failed to delete backup.'));
      } finally {
        setDeletingPath(null);
      }
    },
    [loadBackups, setError, setNotice],
  );

  // ─── Show in Finder ──────────────────────────────────────
  const handleReveal = useCallback(
    async (backup: BackupListWithManifestsEntry) => {
      try {
        setError(null);
        await getUntask().backup.reveal({ path: backup.path });
      } catch (err) {
        setError(err instanceof Error ? err.message : t('Failed to reveal backup.'));
      }
    },
    [setError],
  );

  // ─── Import from file ────────────────────────────────────
  const handleImportFromFile = useCallback(async () => {
    try {
      setIsImporting(true);
      setError(null);

      const picked = await getUntask().backup.pickOffsiteFile();
      if (picked.canceled || !picked.source) return;

      if (picked.format === 'encrypted') {
        setEncryptedFile(picked.source);
        setPassphrase('');
        return;
      }
      const database = picked.format === 'database';
      if (!await getUntask().backup.confirmAction(database ? 'restore-database' : 'restore', picked.source)) {
        return;
      }
      if (database) {
        await getUntask().backup.import({ source: picked.source });
      } else {
        await getUntask().backup.restoreOffsite({ source: picked.source });
      }
      setNotice(t('Backup restored. Reloading app state…'));
      // Refresh in case APP_BACKUP_RESTORED doesn't trigger a full reload
      // (e.g. main window unavailable at the time of restore).
      await loadBackups();
    } catch (err) {
      setError(err instanceof Error ? err.message : t('Failed to import backup.'));
    } finally {
      setIsImporting(false);
    }
  }, [loadBackups, setError, setNotice]);

  const isBusy = isLoadingSettings || isBackingUpNow;

  return (
    <div role="tabpanel" id="settings-panel-backup" className="space-y-3">
      {/* ── Section 1: Automatic Backups ── */}
      <SettingsSection title={t('Automatic Backups')}>
        <SettingsRow
          label={t('Backup folder')}
          hint={t('Pick a cloud-synced folder (iCloud Drive, Dropbox) to keep backups off this machine.')}
        >
          <div className="flex items-center gap-1.5">
            <span className="max-w-[220px] truncate text-[11px] text-muted-foreground">
              {destination || t('Not set')}
            </span>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 text-[11px]"
              onClick={() => void handlePickFolder()}
              disabled={isBusy}
            >
              {t('Change…')}
            </Button>
          </div>
        </SettingsRow>

        <SettingsRow label={t('Frequency')} hint={t('How often automatic backups run.')}>
          <SettingsSelect
            options={FREQUENCY_OPTIONS.map((o) => ({ value: o.value, label: t(o.label) }))}
            value={frequency}
            onChange={(value) => {
              const next = value as BackupSettingsFrequency;
              setFrequency(next);
              void saveSettings({ frequency: next });
            }}
            disabled={isBusy}
            aria-label={t('Backup frequency')}
            className="w-32"
          />
        </SettingsRow>

        <SettingsRow label={t('Keep')} hint={t('Maximum number of backups to keep.')}>
          <SettingsSelect
            options={RETENTION_OPTIONS.map(option => ({ ...option, label: t(option.label) }))}
            value={retention}
            onChange={(value) => {
              setRetention(value);
              void saveSettings({ retention: value });
            }}
            disabled={isBusy}
            aria-label={t('Backup retention')}
            className="w-28"
          />
        </SettingsRow>

        <SettingsRow label={t('Last backup')} hint={t('When the most recent backup was created.')}>
          <div className="flex items-center gap-3">
            <span className="text-[11px] text-muted-foreground">
              {settings?.lastRunAt ? formatDate(settings.lastRunAt) : t('Never')}
            </span>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 text-[11px]"
              onClick={() => void handleBackUpNow()}
              disabled={isBusy}
            >
              {isBackingUpNow ? t('Backing up…') : t('Back up now')}
            </Button>
          </div>
        </SettingsRow>
      </SettingsSection>

      {/* ── Section 2: Backup History ── */}
      <SettingsSection title={t('Backup History')}>
        {isLoadingBackups ? (
          <div className="px-2 py-2">
            <p className="text-[11px] text-muted-foreground">{t('Loading…')}</p>
          </div>
        ) : backups.length === 0 ? (
          <div className="px-2 py-2">
            <p className="text-[11px] text-muted-foreground">{t('No backups found.')}</p>
          </div>
        ) : (
          backups.map((backup) => {
            const isRestoring = restoringPath === backup.path;
            const isDeleting = deletingPath === backup.path;
            const isRowBusy = isRestoring || isDeleting || restoringPath !== null || deletingPath !== null;

            return (
              <div
                key={backup.path}
                className="border-t border-border/40 px-2 py-2 first:border-t-0"
              >
                <div className="flex items-center justify-between gap-3">
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <p className="text-[12px] font-medium text-foreground">
                      {formatDate(backup.createdAt)}
                    </p>
                    <p className="text-[11px] text-muted-foreground">
                      {t('{tasks} tasks · {notes} notes · {attachments} attachments', { tasks: backup.taskCount, notes: backup.noteCount, attachments: backup.attachmentCount })}
                      {' · '}
                      {formatSize(backup.sizeBytes)}
                    </p>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      onClick={() => void handleRestore(backup)}
                      disabled={isRowBusy}
                      className="text-[11px] text-muted-foreground transition-colors hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
                    >
                      {isRestoring ? t('Restoring…') : t('Restore')}
                    </button>
                    <span className="text-[11px] text-border">·</span>
                    <button
                      type="button"
                      onClick={() => void handleDelete(backup)}
                      disabled={isRowBusy}
                      className="text-[11px] text-muted-foreground transition-colors hover:text-destructive disabled:pointer-events-none disabled:opacity-50"
                    >
                      {isDeleting ? t('Deleting…') : t('Delete')}
                    </button>
                    <span className="text-[11px] text-border">·</span>
                    <button
                      type="button"
                      onClick={() => void handleReveal(backup)}
                      disabled={isRowBusy}
                      className="text-[11px] text-muted-foreground transition-colors hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
                    >
                      {t('Show in Finder')}
                    </button>
                  </div>
                </div>
              </div>
            );
          })
        )}

        {encryptedFile && (
          <form className="space-y-2 border-t border-border/40 p-2 text-xs" onSubmit={async (event) => {
            event.preventDefault();
            try {
              if (!await getUntask().backup.confirmAction('restore-database', encryptedFile)) { return; }
              setIsImporting(true);
              setError(null);
              await getUntask().backup.import({source: encryptedFile, passphrase});
              setEncryptedFile(null);
            } catch (error) {
              setError(error instanceof Error ? error.message : t('Failed to restore backup.'));
            } finally {
              setPassphrase('');
              setIsImporting(false);
            }
          }}>
            <label className="flex flex-col gap-1">
              {t('Passphrase for {file}', { file: encryptedFile.split('/').pop() ?? encryptedFile })}
              <input autoFocus type="password" autoComplete="off" value={passphrase}
                className="rounded border bg-background p-1" onChange={event => setPassphrase(event.target.value)} />
            </label>
            <Button type="submit" size="sm" disabled={isImporting || !passphrase}>{t('Restore backup')}</Button>
            <Button type="button" size="sm" variant="ghost" onClick={() => {
              setEncryptedFile(null);
              setPassphrase('');
            }}>{t('Cancel')}</Button>
          </form>
        )}
        <div className="flex items-center justify-end border-t border-border/40 px-2 pt-2">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-7 text-[11px]"
            onClick={() => void handleImportFromFile()}
            disabled={isImporting || restoringPath !== null || deletingPath !== null}
          >
            {isImporting ? t('Importing…') : t('Import from file…')}
          </Button>
        </div>
      </SettingsSection>
    </div>
  );
};
