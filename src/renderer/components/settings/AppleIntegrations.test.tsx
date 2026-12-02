// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { SettingsReminders } from './SettingsReminders';

it('requires an explicit account and switches the two services independently', async () => {
  const account = { id: 'icloud', title: 'iCloud' };
  const status = { enabled: false, authorized: false, calendarId: null, syncedCount: 0 };
  const reminders = {
    enabled: false, authorized: false, syncedCount: 0, lastSyncAt: null, hasLinkedList: false,
    sourceTitle: null, sourceId: null, syncFilter: 'due_date_only', importEnabled: true,
  };
  const api = {
    settings: { get: vi.fn(async (key: string) => key === 'notifications.daily_times' ? '["09:00","14:00"]' : null), set: vi.fn() },
    notifications: {
      probePermission: vi.fn().mockResolvedValue({status: 'denied'}),
      occurrences: vi.fn().mockResolvedValue({ items: [{
        signal:'call.1', taskId:'call', title:'Return call', at:1, state:'unconfirmed', active:true, actionable:true, snoozeUntil:null,
      }], nextCursor:null }),
      snooze: vi.fn().mockResolvedValue({applied:true}),
    },
    reminders: {
      getStatus: async () => ({ ...reminders }), onSyncStatus: () => () => {},
      requestAccess: vi.fn(async () => { reminders.authorized = true; return { granted: true }; }),
      listSources: vi.fn(async () => [account]),
      toggle: vi.fn(async (value: boolean, _account?: string) => { reminders.enabled = value; }),
    },
    calendar: {
      getStatus: async () => ({ ...status }), onSyncStatus: () => () => {},
      requestAccess: vi.fn(async () => { status.authorized = true; return { granted: true }; }),
      toggle: vi.fn(async (value: boolean, _account?: string) => { status.enabled = value; }),
      listSources: vi.fn(async () => [account]), sync: vi.fn(async () => {}),
    },
  };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', api);
  const host = document.createElement('div');
  const root = createRoot(host);
  const settings = <SettingsReminders setError={vi.fn()} setNotice={vi.fn()} />;
  const section = (name: string) => [...host.querySelectorAll('section')].find(item => item.querySelector('h3')?.textContent === name)!;
  const click = async (container: Element, label: string) => {
    const button = [...container.querySelectorAll('button')].find(item => item.textContent === label)!;
    expect(button.disabled).toBe(false);
    await act(() => button.click());
  };
  const select = async (name: string, value: string) => {
    const input = host.querySelector<HTMLSelectElement>(`[aria-label="${name}"]`)!;
    await act(() => { input.value = value; input.dispatchEvent(new Event('change', {bubbles:true})); });
  };
  try {
    await act(() => root.render(settings));
    const notifications = section('Notifications');
    const days = [...notifications.querySelectorAll<HTMLInputElement>('input[type=checkbox]')];
    expect(days).toHaveLength(7);
    expect(days.every(day => day.checked)).toBe(true);
    await act(() => days[0].click());
    expect(api.settings.set).toHaveBeenLastCalledWith('notifications.board_weekdays', '[2,3,4,5,6,7]');
    await act(() => notifications.querySelector<HTMLButtonElement>('[aria-label="Remove 14:00"]')!.click());
    expect(api.settings.set).toHaveBeenLastCalledWith('notifications.daily_times', '["09:00"]');
    expect(days[0].checked).toBe(false);
    const activity = section('Task reminders');
    await click(activity, 'History');
    expect(activity.querySelector('li')?.textContent).toContain('Delivery unconfirmed');
    expect(activity.querySelector('time')?.dateTime).toBe('1970-01-01T00:00:01.000Z');
    await click(activity, '2 hours');
    expect(api.notifications.snooze).toHaveBeenCalledWith('call.1', '2h');
    await click(activity, 'Upcoming');
    expect(api.notifications.occurrences).toHaveBeenLastCalledWith({view:'upcoming',cursor:undefined});
    expect(api.reminders.requestAccess).not.toHaveBeenCalled();
    expect(api.calendar.toggle).not.toHaveBeenCalled();
    await click(section('Apple Calendar'), 'On');
    expect(api.calendar.toggle).not.toHaveBeenCalled();
    await select('Calendar account', account.id);
    await click(section('Apple Calendar'), 'Connect');
    expect(api.calendar.toggle).toHaveBeenLastCalledWith(true, account.id);
    expect(api.reminders.toggle).not.toHaveBeenCalled();
    await click(section('Apple Reminders'), 'On');
    expect(api.reminders.toggle).not.toHaveBeenCalled();
    await select('Reminders account', account.id);
    await click(section('Apple Reminders'), 'Connect');
    expect(api.reminders.toggle).toHaveBeenLastCalledWith(true, account.id);
    await click(section('Apple Reminders'), 'Off');
    expect(status.enabled).toBe(true);

    await click(section('Apple Calendar'), 'Sync');
    expect(api.calendar.sync).toHaveBeenCalledOnce();
    await click(section('Apple Calendar'), 'Off');
    expect(status.enabled).toBe(false);
    expect(api.reminders.toggle).toHaveBeenCalledTimes(2);
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
