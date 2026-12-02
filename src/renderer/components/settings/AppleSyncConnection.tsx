import { t } from '../../lib/i18n';
import { useState } from 'react';
import { getUntask } from '../../lib/untask';
import type { AppleAccount } from '../../../types/ipc';
import { SegmentedControl } from './SegmentedControl';
import { SettingsRow } from './SettingsRow';

type Props = {
  service: 'reminders' | 'calendar';
  hint: string;
  enabled: boolean;
  authorized: boolean;
  sourceId: string | null;
  linked: boolean;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  reload: () => Promise<void>;
  setError: (message: string | null) => void;
};

export function AppleSyncConnection({ service, hint, enabled, authorized, sourceId, linked, busy, setBusy, reload, setError }: Props) {
  const name = service === 'reminders' ? t('Reminders') : t('Calendar');
  const [accounts, setAccounts] = useState<AppleAccount[] | null>(null);
  const [selected, setSelected] = useState('');

  // Keep the switch off until an explicit account choice establishes the link.
  async function choose() {
    if (enabled || accounts) { return; }
    setBusy(true);
    setError(null);
    try {
      const api = getUntask()[service];
      if (!authorized && !(await api.requestAccess()).granted) {
        const pane = service === 'reminders' ? t('Reminders') : t('Calendars');
        throw new Error(t('Allow Takt in System Settings → Privacy & Security → {pane}.', { pane }));
      }
      const sources = await api.listSources();
      if (!sources.length && !linked) {
        throw new Error(t('No writable account found. Enable {name} for your iCloud account in System Settings.', { name }));
      }
      setSelected(sources.find(source => source.id === sourceId)?.id ?? '');
      setAccounts(sources);
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally { setBusy(false); }
  }

  async function toggle(next: 'on' | 'off') {
    const on = next === 'on';
    if (!on && !enabled) { setAccounts(null); return; }
    setBusy(true);
    setError(null);
    try {
      await getUntask()[service].toggle(on, on && selected ? selected : undefined);
      setAccounts(null);
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      // A connection can succeed while its first sync fails. Always read back its saved state.
      try { await reload(); } finally { setBusy(false); }
    }
  }

  return <>
    <SettingsRow label={t('Sync with {name}', { name })} hint={hint}>
      <SegmentedControl options={[{ value: 'on', label: t('On') }, { value: 'off', label: t('Off') }]}
        value={enabled ? 'on' : 'off'} disabled={busy} onChange={value => void (value === 'on' ? choose() : toggle('off'))} />
    </SettingsRow>
    {!enabled && accounts && (
      <SettingsRow label={t('{name} account', { name })} hint={service === 'reminders' ? t('Takt uses or creates a list named Takt in this account.') : t('Takt uses or creates a calendar named Takt in this account.')}>
        <select aria-label={t('{name} account', { name })} className="max-w-40 rounded border bg-background px-2 py-1 text-xs"
          value={selected} disabled={busy} onChange={event => setSelected(event.target.value)}>
          <option value="">{linked ? service === 'reminders' ? t('Previously linked list') : t('Previously linked calendar') : t('Choose account…')}</option>
          {accounts.map(source => <option key={source.id} value={source.id}>{source.title}</option>)}
        </select>
        <button type="button" className="ml-2 rounded border px-2 py-1 text-xs disabled:opacity-40"
          disabled={busy || (!selected && !linked)} onClick={() => void toggle('on')}>{t('Connect')}</button>
      </SettingsRow>
    )}
  </>;
}
