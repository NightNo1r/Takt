import { useState } from 'react';
import { setLanguage, useLanguage, useT } from '../lib/i18n';

export function LanguageSwitch() {
  const current = useLanguage();
  const t = useT();
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);

  async function choose(next: typeof current) {
    if (next === current || saving) { return; }
    setSaving(true);
    setFailed(false);
    try {
      await setLanguage(next);
    } catch {
      setFailed(true);
    } finally {
      setSaving(false);
    }
  }

  return (
    <div>
      <div role="group" aria-label="Language / Язык" className="inline-flex items-center gap-0.5 rounded-md border border-border p-0.5 font-mono text-xs">
        {(['en', 'ru'] as const).map((code) => (
          <button key={code} type="button" lang={code} aria-label={code === 'en' ? 'English' : 'Русский'}
            aria-pressed={current === code} disabled={saving} onClick={() => void choose(code)}
            className="rounded px-2 py-1 text-muted-foreground hover:text-foreground aria-pressed:bg-accent aria-pressed:text-foreground">
            {code.toUpperCase()}
          </button>
        ))}
      </div>
      {failed && <p role="alert" className="mt-1 text-xs text-destructive">{t('Could not save the language.')}</p>}
    </div>
  );
}
