// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';

import { APP_VIEW_ORDER, useAppStore } from './appStore';

describe('appStore navigation', () => {
  it('uses Today | Tasks | Inbox as primary task navigation order', () => {
    expect(APP_VIEW_ORDER.slice(0, 3)).toEqual(['today', 'tasks', 'inbox']);
  });

  it('routes to tasks view without forcing the chat overlay to peek', () => {
    useAppStore.setState({
      activeView: 'today',
      manualNavigationVersion: 0,
      chatOverlayState: 'open',
      newTaskTrigger: 0,
    });

    useAppStore.getState().setView('tasks');
    const state = useAppStore.getState();

    expect(state.activeView).toBe('tasks');
    expect(state.manualNavigationVersion).toBe(1);
    expect(state.chatOverlayState).toBe('open');
  });

  it('setViewFromAssistant changes view without counting manual navigation', () => {
    useAppStore.setState({
      activeView: 'today',
      manualNavigationVersion: 3,
      chatOverlayState: 'open',
      newTaskTrigger: 0,
    });

    useAppStore.getState().setViewFromAssistant('inbox');
    const state = useAppStore.getState();

    expect(state.activeView).toBe('inbox');
    expect(state.manualNavigationVersion).toBe(3);
  });

  it('toggleChatOverlay toggles between peek and open', () => {
    useAppStore.setState({
      chatOverlayState: 'peek',
    });

    useAppStore.getState().toggleChatOverlay();
    expect(useAppStore.getState().chatOverlayState).toBe('open');

    useAppStore.getState().toggleChatOverlay();
    expect(useAppStore.getState().chatOverlayState).toBe('peek');
  });

  it('closeChatOverlayLayer steps open -> peek and stays at peek', () => {
    useAppStore.setState({
      chatOverlayState: 'open',
    });

    useAppStore.getState().closeChatOverlayLayer();
    expect(useAppStore.getState().chatOverlayState).toBe('peek');

    useAppStore.getState().closeChatOverlayLayer();
    expect(useAppStore.getState().chatOverlayState).toBe('peek');
  });
});

describe('profile tab order', () => {
  afterEach(() => {
    useAppStore.setState({ tabOrder: [...APP_VIEW_ORDER], tabOrderBusy: false });
    vi.unstubAllGlobals();
  });

  it('remembers a move in one profile, independent of the active view and of other profiles', async () => {
    const settings = new Map<string, string>();
    let profile = 'first';
    const set = vi.fn(async (key, value) => { settings.set(profile + key, value); });
    vi.stubGlobal('untask', { settings: { set, get: async (key: string) => settings.get(profile + key) ?? null } });
    const store = useAppStore.getState();
    const active = store.activeView;
    await store.moveTab('overdue', 0);
    expect(useAppStore.getState().activeView).toBe(active);
    expect(useAppStore.getState().tabOrder[0]).toBe('overdue');
    await store.moveTab('overdue', 0);
    expect(set).toHaveBeenCalledTimes(1);

    profile = 'second';
    await store.loadTabOrder();
    expect(useAppStore.getState().tabOrder).toEqual(APP_VIEW_ORDER);
    profile = 'first';
    await store.loadTabOrder();
    expect(useAppStore.getState().tabOrder).toEqual(['overdue', 'today', 'tasks', 'inbox', 'notes', 'upcoming']);
  });

  it('keeps recognized tabs in order and appends missing tabs from the defaults', async () => {
    const get = vi.fn().mockResolvedValueOnce('["notes","removed","notes","today"]')
      .mockResolvedValueOnce('invalid JSON');
    vi.stubGlobal('untask', { settings: { get } });
    const store = useAppStore.getState();
    await store.loadTabOrder();
    expect(useAppStore.getState().tabOrder).toEqual(['notes', 'today', 'tasks', 'inbox', 'upcoming', 'overdue']);
    await store.loadTabOrder();
    expect(useAppStore.getState().tabOrder).toEqual(APP_VIEW_ORDER);
  });

  it('keeps the previous order on write failure and releases the controls for retry', async () => {
    const set = vi.fn().mockRejectedValueOnce(new Error('disk full')).mockResolvedValueOnce({});
    vi.stubGlobal('untask', { settings: { set } });
    const store = useAppStore.getState();
    await store.moveTab('notes', 0);
    expect(useAppStore.getState().tabOrder).toEqual(APP_VIEW_ORDER);
    await store.moveTab('notes', 0);
    expect(useAppStore.getState().tabOrder[0]).toBe('notes');
  });
});
