// @vitest-environment jsdom
import type { BlockNoteEditor } from '@blocknote/core';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { ipcRenderer } from '../../../preload/transport';
import { setLanguage } from '../../lib/i18n';
import { BlockEditor } from './BlockEditor';

vi.mock('../providers/ThemeProvider', () => ({ useTheme: () => ({ resolvedTheme: 'light' }) }));

it('keeps unsaved text when switching the BlockNote dictionary', async () => {
  const invoke = vi.spyOn(ipcRenderer, 'invoke').mockResolvedValueOnce('ru').mockResolvedValueOnce('en');
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const el = document.body.appendChild(document.createElement('div'));
  const root = createRoot(el);
  const editorRef = { current: null as BlockNoteEditor | null };
  try {
    await act(() => root.render(<BlockEditor content="" onChange={() => undefined} editorRef={editorRef} />));
    const editor = editorRef.current!;
    await act(() => { editor.updateBlock(editor.document[0], { content: 'Несохранённый черновик' }); });
    await act(() => setLanguage('ru'));
    expect(editorRef.current!.dictionary.slash_menu.paragraph.title).toBe('Параграф');
    expect(JSON.stringify(editorRef.current!.document)).toContain('Несохранённый черновик');
  } finally {
    await act(() => root.unmount());
    await setLanguage('en');
    el.remove();
    invoke.mockRestore();
    vi.unstubAllGlobals();
  }
});
