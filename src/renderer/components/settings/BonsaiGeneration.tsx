import { t } from '../../lib/i18n';
import { useEffect, useState } from 'react';
import { getUntask } from '../../lib/untask';
import type { BonsaiSettings } from '../../../types/ipc';
import { SettingsRow } from './SettingsRow';
import { SettingsSection } from './SettingsSection';

const fields = [
  { key: 'draftTokens', label: 'Draft tokens', min: 1, max: 16, step: 1,
    hint: 'Tokens proposed at once when MTP is on. A larger draft costs more to verify when predictions miss.' },
  { key: 'topK', label: 'Top K', min: 0, max: 248_320, step: 1,
    hint: 'Keep up to K likely tokens at each step. Smaller values narrow the choices. Set 0 to skip this cutoff.' },
  { key: 'topP', label: 'Top P', min: 0, max: 1, step: 'any',
    hint: 'Keep the most likely tokens until their probabilities add up to P. Lower values narrow the choices. Set 1 to skip this cutoff.' },
  { key: 'temperature', label: 'Temperature', min: 0, max: 2, step: 'any',
    hint: 'Set 0 to choose the most likely token each time. Higher values make replies more varied.' },
] as const;

type GenerationProps = {
  supportsMtp: boolean;
  busy: boolean;
  onBusyChange: (busy: boolean) => void;
};

export function BonsaiGeneration({ supportsMtp, busy, onBusyChange }: GenerationProps) {
  const [settings, setSettings] = useState<BonsaiSettings | null>(null);
  const [message, setMessage] = useState('');
  useEffect(() => {
    let mounted = true;
    getUntask().chat.getBonsaiSettings().then(value => {
      if (mounted) {
        setSettings(value);
      }
    }).catch(error => {
      if (mounted) { setMessage(String(error)); }
    });
    return () => { mounted = false; };
  }, []);

  // Rust persists a valid change before restarting the model. Read it back if startup fails.
  async function apply(next: BonsaiSettings) {
    if (!settings || busy) { return; }
    const previous = settings;
    setSettings(next);
    onBusyChange(true);
    setMessage(t('Applying settings…'));
    try {
      setSettings(await getUntask().chat.setBonsaiSettings(next));
      setMessage('');
    } catch (error) {
      setSettings(await getUntask().chat.getBonsaiSettings().catch(() => previous));
      setMessage(String(error));
    } finally {
      onBusyChange(false);
    }
  }

  return (
    <SettingsSection title={t('Bonsai 9B generation')}>
      {settings && (
        <fieldset disabled={busy}>
          {supportsMtp && (
            <SettingsRow label={t('Multi-token prediction (MTP)')}
              hint={t('A draft head proposes tokens for the model to verify. Speed depends on the Mac and how often the predictions match.')}>
              <input aria-label={t('Multi-token prediction (MTP)')} type="checkbox" checked={settings.mtp}
                onChange={event => void apply({ ...settings, mtp: event.target.checked })} />
            </SettingsRow>
          )}
          {fields.filter(({ key }) => supportsMtp || key !== 'draftTokens').map(({ key, label, min, max, step, hint }) => (
            <SettingsRow key={key} label={t(label)} hint={t(hint)}>
              <input key={settings[key]} type="number" aria-label={t(label)} name={key}
                min={min} max={max} step={step} required defaultValue={settings[key]}
                disabled={key === 'draftTokens' && !settings.mtp}
                onKeyDown={event => {
                  if (event.key === 'Enter') { event.currentTarget.blur(); }
                }}
                onBlur={event => {
                  const input = event.currentTarget;
                  if (!input.validity.valid) {
                    setMessage(input.validationMessage);
                    input.value = String(settings[key]);
                  } else if (input.valueAsNumber !== settings[key]) {
                    void apply({ ...settings, [key]: input.valueAsNumber });
                  }
                }}
                className="w-20 rounded border border-border bg-background px-2 py-1 text-[12px] disabled:opacity-40" />
            </SettingsRow>
          ))}
        </fieldset>
      )}
      {message && <p role="status" className="px-2 py-1 text-[11px] text-muted-foreground">{message}</p>}
    </SettingsSection>
  );
}
